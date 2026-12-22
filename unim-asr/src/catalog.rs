//! 음성 인식 엔진·모델 카탈로그·설치 상태. UNIM 에서는 코어 `unim::voice_models` 가 다시 내보내
//! unim-voice·CLI·설정 앱이 함께 읽는다.
//!
//! 구조는 두 층이다.
//! - **엔진**([`ENGINES`]): 모델 파일을 올려 받아쓰는 추론 라이브러리. 엔진마다 다루는 파일 확장자가 있다.
//!   이 크레이트의 `engine` 모듈(기능 `engine`)이 같은 id 로 구현을 고른다.
//! - **모델**([`CATALOG`]): 받을 수 있는 모델 파일. 항목마다 엔진·고정 커밋·sha256·크기·라이선스·
//!   고지 문구·자동 선택 순위를 담는다. 모델을 늘릴 때는 항목 하나를 넣는다.
//!
//! 언어 판별 모델은 [`LANGID_CATALOG`] 에 따로 둔다(인식 모델 목록·자동 선택에 섞이지 않는다).
//!
//! 카탈로그 밖의 파일도 사용자 모델 폴더에 넣으면 `local:<파일 이름>` 모델로 고를 수 있다
//! ([`local_models`]). 엔진은 확장자로 정한다.
//!
//! 모델 파일은 패키지에 넣지 않고(수백 MB) 사용자가 동의한 뒤 받는다(`unim-voice --download-model`).
//! 이 모듈은 std 만 쓴다 — HTTP·해시는 `download` 모듈(기능 `download`)에 있다. 폴더는 언제나 인자로 받는다.
//! 어느 폴더를 볼지(UNIM 은 `~/.local/share/unim/models` 등)는 부르는 쪽이 정한다.
//! 고정한 커밋·sha256·크기를 바꿀 때는 셋을 함께 갱신한다.

use std::io;
use std::path::{Path, PathBuf};

use crate::{VoiceBackend, VoiceEngine, VoiceModel};

/// 인식 엔진 한 종.
#[derive(Debug, Clone, Copy)]
pub struct EngineInfo {
    pub id: VoiceEngine,
    /// 사람이 읽는 이름
    pub title: &'static str,
    /// 이 엔진이 올리는 모델 파일 확장자(소문자, 점 포함)
    pub extensions: &'static [&'static str],
    /// 엔진 소개 쪽 주소
    pub page_url: &'static str,
}

/// 알려진 엔진. 실제로 쓸 수 있는지는 빌드(unim-asr 의 cargo feature)가 정한다.
pub const ENGINES: [EngineInfo; 2] = [
    EngineInfo {
        id: VoiceEngine::id("transcribe-cpp"),
        title: "transcribe.cpp",
        extensions: &[".gguf"],
        page_url: "https://github.com/handy-computer/transcribe.cpp",
    },
    // 모델이 여러 파일(인코더·디코더·토큰 목록)이라 직접 넣은 한 파일(`local:`)로는 고르지 않는다.
    EngineInfo {
        id: VoiceEngine::id("sherpa-onnx"),
        title: "sherpa-onnx",
        extensions: &[],
        page_url: "https://github.com/k2-fsa/sherpa-onnx",
    },
];

/// 설정에서 고를 수 있는 엔진 — 자동 + 고를 모델이 있는 엔진(카탈로그 모델이 있거나 `local:` 확장자가 있는 엔진).
/// 모델이 하나도 없는 엔진(지금 sherpa-onnx)은 코드·등록은 남기되 고르게 하지 않는다 — 모델을 더하면 다시 보인다.
#[must_use]
pub fn selectable_engines() -> Vec<VoiceEngine> {
    VoiceEngine::ALL
        .into_iter()
        .filter(|e| {
            *e == VoiceEngine::Auto
                || CATALOG.iter().any(|c| c.engine == *e)
                || engine_info(*e).is_some_and(|i| !i.extensions.is_empty())
        })
        .collect()
}

/// 엔진 정보. `Auto` 는 `None`.
#[must_use]
pub fn engine_info(e: VoiceEngine) -> Option<&'static EngineInfo> {
    ENGINES.iter().find(|i| i.id == e)
}

/// 파일 이름의 확장자로 엔진을 정한다.
#[must_use]
pub fn engine_for_file(name: &str) -> Option<VoiceEngine> {
    let l = name.to_ascii_lowercase();
    ENGINES.iter().find(|i| i.extensions.iter().any(|x| l.ends_with(x))).map(|i| i.id)
}

/// 어떤 장치에 맞는 모델인가 — UI 가 번역한 짧은 설명을 붙인다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// GPU 권장 · 정확도 우선
    Gpu,
    /// CPU 권장 · 가볍고 빠름
    Cpu,
    /// 구음장애 음성에 맞춘 모델
    Dysarthria,
}

/// 여러 파일 모델의 덧붙는 파일 한 개(같은 저장소·커밋).
#[derive(Debug, Clone, Copy)]
pub struct ModelFile {
    pub name: &'static str,
    pub size: u64,
    /// 파일 sha256 (소문자 hex)
    pub sha256: &'static str,
}

/// 받을 수 있는 모델 한 건.
#[derive(Debug, Clone, Copy)]
pub struct CatalogEntry {
    /// 설정 파일·CLI id (`engine.voice.model`)
    pub id: &'static str,
    pub engine: VoiceEngine,
    /// 사람이 읽는 이름
    pub title: &'static str,
    /// Hugging Face 저장소(`소유자/이름`)
    pub repo: &'static str,
    /// 고정한 커밋(40자 hex) — 저장소가 바뀌어도 같은 파일을 받는다
    pub commit: &'static str,
    /// 저장소 안의 파일 이름 = 내려받아 저장하는 이름
    pub file: &'static str,
    /// 바이트 크기
    pub size: u64,
    /// 파일 sha256 (소문자 hex)
    pub sha256: &'static str,
    pub license: &'static str,
    /// 모델 소개 쪽 주소 (UI 링크용)
    pub page_url: &'static str,
    /// 엔진에 줄 언어 힌트. 자동 판별 모델이 외국어를 지어내므로 한국어로 고정한다.
    pub language: &'static str,
    pub fit: Fit,
    /// 받기 전에 보여야 하는 출처·라이선스 고지(배포처가 정한 문구 그대로). 없으면 `None`.
    pub notice: Option<&'static str>,
    /// 자동 선택 순위(GPU 를 쓸 때, 작을수록 먼저). `None` 은 자동 후보가 아니다.
    pub auto_gpu: Option<u8>,
    /// 자동 선택 순위(CPU 를 쓸 때)
    pub auto_cpu: Option<u8>,
    /// 주 파일(`file`) 말고 함께 받아야 하는 파일들(sherpa-onnx 의 decoder·joiner·tokens 등). 한 파일 모델은 빈 목록.
    pub extra_files: &'static [ModelFile],
    /// 모델 폴더 아래의 하위 폴더 — 여러 파일 모델은 파일 이름이 겹치므로 모델마다 폴더를 둔다. 한 파일 모델은 `None`.
    pub subdir: Option<&'static str>,
    /// 엔진만 해석하는 모델 종류(sherpa-onnx 의 `transducer`·`dolphin`·`omnilingual` 등). 엔진이 파일 이름만으로
    /// 구조를 아는 모델은 `None`. 이 모듈은 값을 읽지 않고 `engine` 모듈이 엔진에 그대로 넘긴다.
    pub kind: Option<&'static str>,
    /// 한 번에 넣을 수 있는 음성 길이(초). 넘으면 잘라서 넣는다. `None` 은 제한을 두지 않는다.
    pub max_secs: Option<f32>,
    /// 설정 화면이 보일 옵션(모델을 올리지 않고 안다). 실제 적용은 엔진이 올린 모델의 능력으로 다시 거른다.
    pub options: OptionCaps,
}

/// 카탈로그 모델이 받는 옵션([`crate::VoiceModelOptions`]). 문장부호 처리는 모든 모델이 받는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptionCaps {
    /// 숫자 변환(ITN) 스위치
    pub itn: bool,
    /// 언어 자동 판별(`auto`)을 보인다 — 실측에서 한국어를 지키는 모델만(docs/dev/architecture/voice-model-options.md 「언어 실측」).
    pub auto_language: bool,
    /// 영어(`en`)를 보인다.
    pub english: bool,
}

impl OptionCaps {
    /// 한국어 고정만(언어 옵션을 보이지 않는다).
    pub const KO_ONLY: OptionCaps = OptionCaps { itn: false, auto_language: false, english: false };
    /// 인식 옵션이 없는 모델(언어 판별 모델 등).
    pub const NONE: OptionCaps = OptionCaps { itn: false, auto_language: false, english: false };
    /// 카탈로그 밖 파일 — 모델을 모르니 다 보이고, 못 하는 옵션은 엔진이 무시한다.
    pub const UNKNOWN: OptionCaps = OptionCaps { itn: true, auto_language: true, english: true };
}

/// PL-HFT 모델 공통 고지 끝부분(학습 데이터 출처 + 용도 제한). 고지 문구는 배포처가 정한 그대로다.
macro_rules! pl_hft_data_notice {
    () => {
        concat!(
            "- 학습 데이터 출처: 본 모델은 과학기술정보통신부의 재원으로 한국지능정보사회진흥원(NIA)의 지원을 받아 ",
            "구축된 AI 허브(aihub.or.kr)의 \"구음장애 음성인식 데이터\" 및 \"자유대화 음성(일반남여)\"를 활용하여 ",
            "학습된 2차 저작물입니다. 원천 데이터에 대한 일체의 권리는 데이터 구축 수행기관·참여기관 및 ",
            "한국지능정보사회진흥원에 있으며, 본 모델에는 원천 음성·전사 데이터가 포함되어 있지 않습니다.\n\n",
            "이 모델은 받아쓰기·전사 보조·연구용이에요. 임상·진단에 단독으로 쓰지 마세요."
        )
    };
}

/// 받을 수 있는 모델(Cohere 2026-12-10, PL-HFT 2026-12-15, Qwen3-ASR 2026-12-19 Hugging Face API 로 확인한 값).
/// PL-HFT 고지 문구·조건은 `docs/dev/architecture/voice-pl-hft-dysarthria-models.md`.
pub const CATALOG: [CatalogEntry; 5] = [
    CatalogEntry {
        id: "cohere-transcribe-2.0",
        engine: VoiceEngine::TranscribeCpp,
        title: "Cohere Transcribe 2.0",
        repo: "handy-computer/cohere-transcribe-2.0-gguf",
        commit: "c5ee570b152bafdede71a08da15a10526d889209",
        file: "cohere-transcribe-2.0-Q4_K_M.gguf",
        size: 1_404_711_296,
        sha256: "27ce7f9d9a69bf00353e8d69a17a4a79f070fad993a3e836ab76514589da8890",
        license: "Apache-2.0",
        page_url: "https://huggingface.co/handy-computer/cohere-transcribe-2.0-gguf",
        language: "ko",
        fit: Fit::Gpu,
        notice: None,
        auto_gpu: Some(0),
        // CPU 로는 매우 느리다(2026-12-18, 12코어에서 4분 음성이 20분 넘게 안 끝남) — 다른 모델이 없을 때만.
        auto_cpu: Some(2),
        extra_files: &[],
        subdir: None,
        kind: None,
        max_secs: None,
        options: OptionCaps { itn: false, auto_language: true, english: true },
    },
    CatalogEntry {
        id: "cohere-transcribe-2.0-nano",
        engine: VoiceEngine::TranscribeCpp,
        title: "Cohere Transcribe 2.0 Nano",
        repo: "handy-computer/cohere-transcribe-2.0-nano-gguf",
        commit: "e964315c3683c5c767418452ccce0819f455ac11",
        file: "cohere-transcribe-2.0-nano-Q4_K_M.gguf",
        size: 334_728_224,
        sha256: "96685bb54510d43e6cd7c729d02931a232466721cc4de3cec5d5d4f3438bcf81",
        license: "Apache-2.0",
        page_url: "https://huggingface.co/handy-computer/cohere-transcribe-2.0-nano-gguf",
        language: "ko",
        fit: Fit::Cpu,
        notice: None,
        auto_gpu: Some(3),
        auto_cpu: Some(1),
        extra_files: &[],
        subdir: None,
        kind: None,
        max_secs: None,
        options: OptionCaps { itn: false, auto_language: true, english: true },
    },
    // 개발자 육성 40문장(2026-12-18): 글자 오류율 3.8%(Cohere 2.0 4.6%, Nano 14.4%). CPU 로 1초 음성에 1.7초.
    // ITN 스위치가 없어 숫자를 한글로 적을 때가 있다(「오 분」).
    CatalogEntry {
        id: "qwen3-asr-0.6b",
        engine: VoiceEngine::TranscribeCpp,
        title: "Qwen3-ASR 0.6B",
        repo: "handy-computer/Qwen3-ASR-0.6B-gguf",
        commit: "7e7c69a577fa2725dfedbe34b5e999336e30a19b",
        file: "Qwen3-ASR-0.6B-Q8_0.gguf",
        size: 850_423_456,
        sha256: "f081b2d5e23bd669d92cc331d722a8a0681943b8e6f34b48996fd5c319b5acd8",
        license: "Apache-2.0",
        page_url: "https://huggingface.co/handy-computer/Qwen3-ASR-0.6B-gguf",
        language: "ko",
        fit: Fit::Cpu,
        notice: None,
        auto_gpu: Some(1),
        auto_cpu: Some(0),
        extra_files: &[],
        subdir: None,
        kind: None,
        // 구음장애판과 같은 구조라 같은 길이 제한으로 자른다(말 구간이 29.5초를 넘을 때만 쓰인다).
        max_secs: Some(29.5),
        options: OptionCaps { itn: false, auto_language: true, english: true },
    },
    CatalogEntry {
        id: "qwen3-asr-0.6b-ko-dysarthria",
        engine: VoiceEngine::TranscribeCpp,
        title: "Qwen3-ASR 0.6B 구음장애판 (PL-HFT)",
        repo: "PL-HFT/Qwen3-ASR-0.6B-ko-dysarthria-GGUF",
        commit: "3d6c8f5d0c910e51ed5c1d662f5bda92266a3225",
        file: "qwen3-asr-0.6b-ko-dysarthria-Q6_K.gguf",
        size: 690_418_688,
        sha256: "3086ad50be88f30390ba47d9a08f45f2c9bff83447bd229b09e8e8093094f8f3",
        license: "Apache-2.0",
        page_url: "https://huggingface.co/PL-HFT/Qwen3-ASR-0.6B-ko-dysarthria-GGUF",
        language: "ko",
        fit: Fit::Dysarthria,
        notice: Some(concat!(
            "[음성인식 모델 및 학습 데이터 출처 고지]\n",
            "- 사용 모델: PL-HFT/Qwen3-ASR-0.6B-ko-dysarthria-GGUF (https://huggingface.co/PL-HFT/Qwen3-ASR-0.6B-ko-dysarthria-GGUF)\n",
            "- 기반 모델 및 라이선스: Qwen/Qwen3-ASR-0.6B-hf (Copyright Alibaba Qwen Team) 기반 파생 모델로 Apache License 2.0에 따라 배포됩니다.\n",
            pl_hft_data_notice!(),
        )),
        auto_gpu: None,
        auto_cpu: None,
        extra_files: &[],
        subdir: None,
        kind: None,
        max_secs: Some(29.5),
        options: OptionCaps::KO_ONLY,
    },
    CatalogEntry {
        id: "whisper-large-v3-turbo-ko-dysarthria",
        engine: VoiceEngine::TranscribeCpp,
        title: "Whisper large-v3-turbo 구음장애판 (PL-HFT)",
        repo: "PL-HFT/whisper-large-v3-turbo-ko-dysarthria-GGUF",
        commit: "7a26cd85445d9acde1a2d883a4de7cddb086013f",
        file: "whisper-large-v3-turbo-ko-dysarthria-Q5_0.gguf",
        size: 586_235_040,
        sha256: "27b8a446deaed326ed5a5b8e6e6f8e06fb6cafbe82af2d082a9b6b4df7331406",
        license: "MIT",
        page_url: "https://huggingface.co/PL-HFT/whisper-large-v3-turbo-ko-dysarthria-GGUF",
        language: "ko",
        fit: Fit::Dysarthria,
        notice: Some(concat!(
            "[음성인식 모델 및 학습 데이터 출처 고지]\n",
            "- 사용 모델: PL-HFT/whisper-large-v3-turbo-ko-dysarthria-GGUF (https://huggingface.co/PL-HFT/whisper-large-v3-turbo-ko-dysarthria-GGUF)\n",
            "- 기반 모델 및 라이선스: openai/whisper-large-v3-turbo (Copyright (c) 2022 OpenAI) 기반 파생 모델로 MIT 라이선스에 따라 배포됩니다.\n",
            pl_hft_data_notice!(),
        )),
        // 개발자 육성 글자 오류율 4.9% — GPU 자동 후보로 둔다. CPU 는 1초 음성에 15초 넘게 걸려 뺀다.
        auto_gpu: Some(2),
        auto_cpu: None,
        extra_files: &[],
        subdir: None,
        kind: None,
        max_secs: Some(29.5),
        options: OptionCaps::KO_ONLY,
    },
];

/// 언어 판별 모델(transcribe.cpp `LangId` 역할). 인식 모델과 따로 둔다 — [`entries`]·자동 선택·설정 목록에
/// 나오지 않고, 같은 폴더에 있어도 `local:` 모델로 잡히지 않는다. 받기는 [`CatalogEntry`] 그대로 같은 길을 쓴다.
pub const LANGID_CATALOG: [CatalogEntry; 1] = [CatalogEntry {
    id: "lang-id-voxlingua107-ecapa",
    engine: VoiceEngine::TranscribeCpp,
    title: "VoxLingua107 ECAPA 언어 판별",
    repo: "handy-computer/lang-id-voxlingua107-ecapa-gguf",
    commit: "e59f0f3847e77723b7d58447ef9456fa0c7e9436",
    // FLEURS 다국어 판별률 Q8_0 86.3%·F16 85.17% — 작고 더 맞는 Q8_0
    file: "lang-id-voxlingua107-ecapa-Q8_0.gguf",
    size: 26_693_632,
    sha256: "063e6cb0af3d53085fc7d68356dfde5ecee2ffa7bc79855f7e4ff930081bfe3a",
    license: "Apache-2.0",
    page_url: "https://huggingface.co/handy-computer/lang-id-voxlingua107-ecapa-gguf",
    language: "",
    fit: Fit::Cpu,
    notice: None,
    auto_gpu: None,
    auto_cpu: None,
    extra_files: &[],
    subdir: None,
    kind: None,
    max_secs: None,
    options: OptionCaps::NONE,
}];

/// 언어 판별 모델 항목 전부.
pub fn langid_entries() -> impl Iterator<Item = &'static CatalogEntry> {
    LANGID_CATALOG.iter()
}

/// 언어 판별 모델 파일인가 — 카탈로그 파일이거나 같은 모델의 다른 양자화 판(`lang-id-voxlingua107-ecapa-F16.gguf`).
/// 파일 이름에서 마지막 `-` 뒤(양자화 표시)를 뗀 앞부분으로 본다(대소문자 무시).
#[must_use]
pub fn is_langid_file(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    langid_entries().any(|e| {
        let f = e.file.to_ascii_lowercase();
        n == f || f.rfind('-').is_some_and(|k| n.starts_with(&f[..=k]))
    })
}

/// id 로 언어 판별 모델 항목을 찾는다.
#[must_use]
pub fn langid_entry(id: &str) -> Option<&'static CatalogEntry> {
    langid_entries().find(|e| e.id == id)
}

/// 카탈로그 항목 전부. 이 크레이트의 시험 빌드에서는 시험용 여러 파일 모델(`TEST_ENTRIES`)이 뒤에 붙는다 —
/// 지금 카탈로그에는 여러 파일 모델이 없지만 그 경로(하위 폴더·덧붙는 파일)는 엔진을 위해 남겨 둔다.
pub fn entries() -> impl Iterator<Item = &'static CatalogEntry> {
    let t: &'static [CatalogEntry] = {
        #[cfg(test)]
        {
            &TEST_ENTRIES
        }
        #[cfg(not(test))]
        {
            &[]
        }
    };
    CATALOG.iter().chain(t.iter())
}

/// 시험용 sherpa-onnx 여러 파일 모델(옛 Zipformer 항목). 받지 않는다.
#[cfg(test)]
pub const TEST_ENTRIES: [CatalogEntry; 1] = [CatalogEntry {
    id: "test-sherpa-multi",
    engine: VoiceEngine::SherpaOnnx,
    title: "test multi-file",
    repo: "k2-fsa/sherpa-onnx-zipformer-korean-2024-06-24",
    commit: "4eecf29bd7799383116985ee57ec79239dbab8b4",
    file: "encoder-epoch-99-avg-1.int8.onnx",
    size: 70_784_728,
    sha256: "8b196d723421a0513c98ec25da2c43420c029e817f5e4a90b29ff80291c0af2b",
    license: "Apache-2.0",
    page_url: "https://huggingface.co/k2-fsa/sherpa-onnx-zipformer-korean-2024-06-24",
    language: "ko",
    fit: Fit::Cpu,
    notice: None,
    auto_gpu: None,
    auto_cpu: None,
    extra_files: &[
        ModelFile { name: "decoder-epoch-99-avg-1.int8.onnx", size: 2_844_692, sha256: "2cc8c04ea080a657c18ebc59702e6b049cef08163eba5d68ac5bf707925cb0fb" },
        ModelFile { name: "tokens.txt", size: 60_246, sha256: "016bdf0965029263b7ad01b742366ee542ef0bef38261510e8176ff6f2e9e668" },
    ],
    subdir: Some("test-sherpa-multi"),
    kind: Some("transducer"),
    max_secs: None,
    options: OptionCaps::KO_ONLY,
}];

/// 모델 옵션(`engine.voice.model_options`)의 키 — 카탈로그 모델은 id, 카탈로그 밖 파일은 `local:<파일 이름>`.
/// 경로로 정한다(자동 선택이 고른 모델도 같은 키를 쓴다).
#[must_use]
pub fn options_key(path: &Path) -> String {
    if let Some(e) = entry_for_path(path) {
        return e.id.to_string();
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    format!("{}{name}", VoiceModel::LOCAL_PREFIX)
}

/// 모델이 받는 옵션. 카탈로그 밖(`local:`)은 [`OptionCaps::UNKNOWN`], `auto` 는 `None`.
#[must_use]
pub fn option_caps(m: &VoiceModel) -> Option<OptionCaps> {
    match catalog_entry(m) {
        Some(e) => Some(e.options),
        None => m.local_file().map(|_| OptionCaps::UNKNOWN),
    }
}

/// 카탈로그 모델이면 그 항목. `Auto`·`local:` 은 `None`.
#[must_use]
pub fn catalog_entry(m: &VoiceModel) -> Option<&'static CatalogEntry> {
    entries().find(|e| e.id == m.as_str())
}

/// 엔진의 카탈로그 모델들(카탈로그 순서). `Auto` 는 전부.
pub fn catalog_for(engine: VoiceEngine) -> impl Iterator<Item = &'static CatalogEntry> {
    entries().filter(move |e| engine == VoiceEngine::Auto || e.engine == engine)
}

/// 내려받을 주소 — 커밋을 고정한다.
#[must_use]
pub fn download_url(e: &CatalogEntry) -> String {
    download_url_of(e, e.file)
}

/// 같은 저장소·커밋의 다른 파일 주소(여러 파일 모델).
#[must_use]
pub fn download_url_of(e: &CatalogEntry, name: &str) -> String {
    format!("https://huggingface.co/{}/resolve/{}/{}", e.repo, e.commit, name)
}

/// 모델의 모든 파일 (이름, 크기, sha256) — 주 파일이 먼저.
#[must_use]
pub fn entry_files(e: &CatalogEntry) -> Vec<(&'static str, u64, &'static str)> {
    std::iter::once((e.file, e.size, e.sha256))
        .chain(e.extra_files.iter().map(|f| (f.name, f.size, f.sha256)))
        .collect()
}

/// 모델 파일 크기 합.
#[must_use]
pub fn total_size(e: &CatalogEntry) -> u64 {
    e.size + e.extra_files.iter().map(|f| f.size).sum::<u64>()
}

/// 모델 폴더 안에서 이 모델 파일들이 놓이는 폴더(한 파일 모델은 모델 폴더 그대로).
#[must_use]
pub fn entry_dir(e: &CatalogEntry, base: &Path) -> PathBuf {
    match e.subdir {
        Some(sd) => base.join(sd),
        None => base.to_path_buf(),
    }
}

/// 이 폴더(모델 폴더)에 모델 파일이 전부 있는가.
fn complete_in(e: &CatalogEntry, base: &Path) -> bool {
    let d = entry_dir(e, base);
    entry_files(e).iter().all(|(n, _, _)| d.join(n).is_file())
}

/// 주 파일 경로로 카탈로그 항목을 찾는다(여러 파일 모델은 하위 폴더 이름도 맞아야 한다).
#[must_use]
pub fn entry_for_path(path: &Path) -> Option<&'static CatalogEntry> {
    let name = path.file_name()?.to_str()?;
    let parent = path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str());
    entries().find(|e| e.file == name && (e.subdir.is_none() || e.subdir == parent))
}

/// 모델 → 찾아볼 주 파일의 이름(카탈로그·`local:` 모델). `Auto` 는 `None`.
/// 여러 파일 모델은 하위 폴더 안의 이름이다 — 경로는 [`find_model`] 이 정한다.
#[must_use]
pub fn file_name(m: &VoiceModel) -> Option<&str> {
    match catalog_entry(m) {
        Some(e) => Some(e.file),
        None => m.local_file(),
    }
}

/// 폴더들(우선순위 순)에서 모델의 주 파일 경로를 찾는다. 여러 파일 모델은 파일이 전부 있는 폴더만 본다.
#[must_use]
pub fn find_model(dirs: &[PathBuf], m: &VoiceModel) -> Option<PathBuf> {
    if let Some(e) = catalog_entry(m) { dirs.iter().find(|d| complete_in(e, d)).map(|d| entry_dir(e, d).join(e.file)) } else {
        let n = m.local_file()?;
        dirs.iter().map(|d| d.join(n)).find(|p| p.is_file())
    }
}

/// 모델을 올릴 엔진. 카탈로그는 항목의 엔진, `local:` 은 확장자로 정한다. `Auto` 는 `None`.
pub fn model_engine(m: &VoiceModel) -> Option<VoiceEngine> {
    match catalog_entry(m) {
        Some(e) => Some(e.engine),
        None => m.local_file().and_then(engine_for_file),
    }
}

/// 엔진에 줄 언어 힌트. 카탈로그 밖 모델도 한국어로 고정한다.
#[must_use]
pub fn model_language(m: &VoiceModel) -> &'static str {
    catalog_entry(m).map_or("ko", |e| e.language)
}

/// 자동 선택의 후보 순서(모든 엔진). GPU 면 Cohere 2.0 → Qwen3 0.6B → Whisper 구음장애판 → Nano,
/// CPU 면 Qwen3 0.6B → Nano → Cohere 2.0.
#[must_use]
pub fn auto_order(gpu: bool) -> Vec<VoiceModel> {
    auto_order_for(gpu, VoiceEngine::Auto)
}

/// 엔진을 좁힌 자동 선택 후보 순서 — 항목의 `auto_gpu`/`auto_cpu` 순위대로.
#[must_use]
pub fn auto_order_for(gpu: bool, engine: VoiceEngine) -> Vec<VoiceModel> {
    let mut v: Vec<(u8, &CatalogEntry)> = catalog_for(engine)
        .filter_map(|e| if gpu { e.auto_gpu } else { e.auto_cpu }.map(|r| (r, e)))
        .collect();
    v.sort_by_key(|(r, _)| *r);
    v.into_iter().map(|(_, e)| VoiceModel::catalog(e.id)).collect()
}

/// 실제로 GPU 를 쓰는가. 자동이면 **별도** 그래픽카드가 있을 때만 쓴다(내장 그래픽은 CPU 보다 느렸다 —
/// 회사 PC UHD 630, whisper RTF CPU 0.89~1.30 대 Vulkan 1.84~2.87, 2026-12-02). GPU 로 못 박았으면
/// 내장 그래픽도 쓰고, 장치가 아예 없으면 CPU 다.
#[must_use]
pub fn uses_gpu(backend: VoiceBackend, any_gpu: bool, any_discrete: bool) -> bool {
    match backend {
        VoiceBackend::Auto => any_discrete,
        VoiceBackend::Gpu => any_gpu,
        VoiceBackend::Cpu => false,
    }
}

/// 이 장치에 권장하는 받을 수 있는 모델(모든 엔진) — GPU: Cohere 2.0, CPU: Qwen3-ASR 0.6B.
#[must_use]
pub fn recommended(gpu: bool) -> VoiceModel {
    recommended_for(gpu, VoiceEngine::Auto)
}

/// 엔진을 좁힌 권장 모델 — 자동 순서의 첫 항목. 자동 후보가 없는 엔진이면 그 엔진의 첫 카탈로그 항목,
/// 그 엔진에 카탈로그 모델이 아예 없으면 모든 엔진의 권장 모델.
#[must_use]
pub fn recommended_for(gpu: bool, engine: VoiceEngine) -> VoiceModel {
    auto_order_for(gpu, engine)
        .into_iter()
        .next()
        .or_else(|| catalog_for(engine).next().map(|e| VoiceModel::catalog(e.id)))
        .or_else(|| auto_order(gpu).into_iter().next())
        .unwrap_or(VoiceModel::CohereTranscribe2)
}

/// [`recommended_for`] 와 같되 쓸 수 있는 엔진(`available`, 설치된 unim-voice 에 든 엔진)의 모델만.
/// 그런 후보가 없으면 [`recommended_for`].
pub fn recommended_available(gpu: bool, engine: VoiceEngine, available: impl Fn(VoiceEngine) -> bool) -> VoiceModel {
    auto_order_for(gpu, engine)
        .into_iter()
        .find(|m| model_engine(m).is_some_and(&available))
        .unwrap_or_else(|| recommended_for(gpu, engine))
}

/// 엔진 설정을 바꿀 때 모델을 맞춘다 — 다른 엔진의 모델을 못 박아 두었으면 자동으로.
#[must_use]
pub fn model_for_engine(engine: VoiceEngine, model: &VoiceModel) -> VoiceModel {
    if engine == VoiceEngine::Auto || model.is_auto() || model_engine(model) == Some(engine) {
        model.clone()
    } else {
        VoiceModel::Auto
    }
}

/// 모델 설정을 바꿀 때 엔진을 맞춘다 — 엔진을 골라 두었는데 다른 엔진의 모델이면 그 모델의 엔진으로.
#[must_use]
pub fn engine_for_model(engine: VoiceEngine, model: &VoiceModel) -> VoiceEngine {
    match model_engine(model) {
        Some(e) if engine != VoiceEngine::Auto && !model.is_auto() && e != engine => e,
        _ => engine,
    }
}

/// 폴더들에 직접 넣은 카탈로그 밖 모델 파일 — `local:<파일 이름>` 모델(이름 순, 같은 이름은 앞 폴더).
/// 엔진이 다루는 확장자만 보고, 받는 중인 `.part` 와 카탈로그 파일(대소문자 무시 — Windows 는 같은 파일이다)은 뺀다.
#[must_use]
pub fn local_models(dirs: &[PathBuf]) -> Vec<(VoiceModel, PathBuf)> {
    let mut out: Vec<(VoiceModel, PathBuf)> = Vec::new();
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d) else { continue };
        for ent in rd.flatten() {
            let p = ent.path();
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else { continue };
            if !p.is_file() || engine_for_file(name).is_none() || entries().any(|e| e.file.eq_ignore_ascii_case(name))
                || is_langid_file(name)
            {
                continue;
            }
            let Some(m) = VoiceModel::local(name) else { continue };
            if !out.iter().any(|(o, _)| *o == m) {
                out.push((m, p));
            }
        }
    }
    out.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    out
}

/// `<파일>.<sha256 앞 8자>.part` — 받는 중인 파일. 모델 찾기는 이 이름을 무시한다.
/// 이름에 고정 해시를 넣어 두면 나중에 카탈로그의 커밋·해시가 바뀌어도 옛 조각을 이어받거나 받아들이지 않는다.
#[must_use]
pub fn part_path(final_path: &Path, sha256: &str) -> PathBuf {
    let mut s = final_path.as_os_str().to_owned();
    s.push(format!(".{}.part", sha256.get(..8).unwrap_or(sha256).to_ascii_lowercase()));
    PathBuf::from(s)
}

/// 해시 없는 옛 이름 `<파일>.part` — 지울 때만 쓴다(0.5.0 시험판이 남겼을 수 있다).
#[must_use]
pub fn legacy_part_path(final_path: &Path) -> PathBuf {
    let mut s = final_path.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

/// 모델 한 개의 설치 상태.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallState {
    /// 없음
    Missing,
    /// 받다 멈춤 — 사용자 폴더에 `.part` 가 있다(바이트 수)
    Partial(u64),
    /// 사용자 폴더에 있음 (지울 수 있다)
    InUserDir(PathBuf),
    /// 시스템 폴더 등 읽기 전용 위치에 있음
    InSystemDir(PathBuf),
}

/// 주어진 폴더들(첫 폴더가 사용자 폴더)에서 모델 상태를 본다.
#[must_use]
pub fn install_state(m: &VoiceModel, dirs: &[PathBuf]) -> InstallState {
    if let Some(p) = find_model(dirs, m) {
        let in_user = dirs.first().is_some_and(|u| p.starts_with(u));
        return if in_user { InstallState::InUserDir(p) } else { InstallState::InSystemDir(p) };
    }
    if let (Some(d), Some(e)) = (dirs.first(), catalog_entry(m)) {
        // 받다 멈춤: 이어받을 조각(.part)과, 여러 파일 모델이면 이미 다 받은 파일까지 더한다.
        let ed = entry_dir(e, d);
        let mut have = 0u64;
        let mut any_part = false;
        for (n, _, sha) in entry_files(e) {
            let f = ed.join(n);
            if let Ok(md) = std::fs::metadata(part_path(&f, sha)) {
                if md.is_file() && md.len() > 0 {
                    have += md.len();
                    any_part = true;
                    continue;
                }
            }
            if let Ok(md) = std::fs::metadata(&f) {
                if md.is_file() {
                    have += md.len();
                }
            }
        }
        if any_part || have > 0 {
            return InstallState::Partial(have);
        }
    }
    InstallState::Missing
}

/// 주어진 폴더들에 어느 모델이든 하나라도 설치돼 있는가(카탈로그·직접 넣은 파일) — "모델이 없다" 안내 판정용.
#[must_use]
pub fn any_model_installed_in(dirs: &[PathBuf]) -> bool {
    let dirs = dirs.to_vec();
    entries().any(|e| dirs.iter().any(|d| complete_in(e, d))) || !local_models(&dirs).is_empty()
}

/// 여러 파일 모델을 받는 동안 다운로더가 배타 잠금을 쥐는 파일(모델 하위 폴더 안). 파일과 파일 사이에도
/// 잠금이 비지 않게 하고, 지우기가 받는 중인지 알 수 있게 한다. 한 파일 모델은 `.part` 잠금으로 충분해 없다.
#[must_use]
pub fn download_lock_path(e: &CatalogEntry, base: &Path) -> Option<PathBuf> {
    (!e.extra_files.is_empty()).then(|| entry_dir(e, base).join(".download.lock"))
}

/// 사용자 폴더 `dir` 의 모델 파일과 `.part` 를 지운다. 지운 게 있으면 `true`.
/// 카탈로그에 없는 모델(`Auto`·직접 넣은 `local:` 파일)은 거부한다 — 다른 폴더는 건드리지 않는다.
/// `busy(part)` 가 `true` 인 `.part`(다른 프로세스가 받는 중)가 하나라도 있으면 아무것도 지우지 않고
/// `ErrorKind::WouldBlock` 으로 거절한다. 잠금 검사는 이 크레이트에 의존성을 늘리지 않으려고 부르는 쪽이 넘긴다.
///
/// # Errors
///
/// 파일·입출력이 실패하면 `io::Error` 를 돌려준다.
pub fn remove_user_copy_in(m: &VoiceModel, dir: &Path, busy: &dyn Fn(&Path) -> bool) -> io::Result<bool> {
    let Some(entry) = catalog_entry(m) else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "받을 수 있는 모델이 아니다"));
    };
    // 먼저 전부 확인한다 — 받는 중이면 모델 파일도 건드리지 않는다.
    let ed = entry_dir(entry, dir);
    let mut targets = Vec::new();
    if let Some(lock) = download_lock_path(entry, dir) {
        if lock.exists() && busy(&lock) {
            return Err(io::Error::new(io::ErrorKind::WouldBlock, "다른 곳에서 받는 중"));
        }
        targets.push(lock);
    }
    for (n, _, sha) in entry_files(entry) {
        let f = ed.join(n);
        let parts = [part_path(&f, sha), legacy_part_path(&f)];
        if parts.iter().any(|p| p.exists() && busy(p)) {
            return Err(io::Error::new(io::ErrorKind::WouldBlock, "다른 곳에서 받는 중"));
        }
        targets.extend(parts);
        targets.push(f);
    }
    let mut removed = false;
    for p in targets {
        match std::fs::remove_file(&p) {
            Ok(()) => removed = true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    // 모델 전용 하위 폴더가 비었으면 지운다(다른 파일이 있으면 남긴다).
    if entry.subdir.is_some() {
        let _ = std::fs::remove_dir(&ed);
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("unim-vm-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn catalog_cohere_pair_unchanged() {
        // 0.5.0 의 Cohere 두 항목은 그대로(파일·크기·라이선스) — 이미 받은 파일을 계속 찾는다.
        assert!(catalog_entry(&VoiceModel::Auto).is_none());
        assert_eq!(CATALOG[0].size, 1_404_711_296);
        assert_eq!(CATALOG[1].size, 334_728_224);
        for e in &CATALOG[..2] {
            assert!(e.file.ends_with("-Q4_K_M.gguf"), "{}", e.file);
            assert_eq!(e.license, "Apache-2.0");
            assert!(e.notice.is_none());
        }
    }

    #[test]
    fn catalog_ids_unique_and_parse_back() {
        for (i, e) in CATALOG.iter().enumerate() {
            assert!(CATALOG[..i].iter().all(|o| o.id != e.id && o.file != e.file), "{}", e.id);
            assert_eq!(VoiceModel::parse(e.id).as_ref().map(VoiceModel::as_str), Some(e.id));
            assert_eq!(e.id, e.id.to_ascii_lowercase());
            assert!(engine_info(e.engine).is_some(), "{}", e.id);
            if e.subdir.is_none() {
                assert_eq!(engine_for_file(e.file), Some(e.engine), "{}", e.file);
            }
            for (n, size, sha) in entry_files(e) {
                assert!(size > 0 && sha.len() == 64, "{n}");
                assert!(!n.contains(['/', '\\']), "{n}");
            }
            assert_ne!(e.language, "");
        }
    }

    #[test]
    fn pl_hft_entries_carry_notice() {
        let ids = ["qwen3-asr-0.6b-ko-dysarthria", "whisper-large-v3-turbo-ko-dysarthria"];
        for id in ids {
            let e = catalog_entry(&VoiceModel::parse(id).unwrap()).unwrap();
            assert!(e.repo.starts_with("PL-HFT/"));
            assert_eq!(e.fit, Fit::Dysarthria);
            let n = e.notice.unwrap();
            assert!(n.starts_with("[음성인식 모델 및 학습 데이터 출처 고지]"));
            assert!(n.contains(e.repo) && n.contains("aihub.or.kr"));
            // CPU 로는 쓸 수 없을 만큼 느리다 — CPU 자동 후보가 아니다.
            assert!(e.auto_cpu.is_none());
            assert!(!auto_order(false).iter().any(|m| m.as_str() == id));
        }
        // Qwen3 구음장애판은 기본판보다 나빠(육성 9.2% 대 3.8%) GPU 자동 후보도 아니다.
        assert!(!auto_order(true).iter().any(|m| m.as_str() == ids[0]));
    }

    #[test]
    fn engine_filter_and_local_models() {
        assert_eq!(auto_order_for(true, VoiceEngine::TranscribeCpp), auto_order(true));
        assert_eq!(catalog_for(VoiceEngine::Auto).count(), CATALOG.len() + TEST_ENTRIES.len());
        assert_eq!(catalog_for(VoiceEngine::SherpaOnnx).count(), TEST_ENTRIES.len(), "sherpa 카탈로그 모델은 없다");
        assert_eq!(selectable_engines(), [VoiceEngine::Auto, VoiceEngine::TranscribeCpp]);
        let d = tmp("local");
        std::fs::write(d.join("my-model.GGUF"), b"x").unwrap();
        std::fs::write(d.join(CATALOG[0].file), b"x").unwrap();
        std::fs::write(d.join("x.gguf.12345678.part"), b"x").unwrap();
        std::fs::write(d.join("notes.txt"), b"x").unwrap();
        // 언어 판별 모델은 인식 모델로 잡히지 않는다
        std::fs::write(d.join(LANGID_CATALOG[0].file), b"x").unwrap();
        std::fs::write(d.join("Lang-Id-VoxLingua107-Ecapa-F16.gguf"), b"x").unwrap();
        let l = local_models(std::slice::from_ref(&d));
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].0.as_str(), "local:my-model.GGUF");
        assert_eq!(model_engine(&l[0].0), Some(VoiceEngine::TranscribeCpp));
        assert_eq!(install_state(&l[0].0, std::slice::from_ref(&d)), InstallState::InUserDir(d.join("my-model.GGUF")));
        // 직접 넣은 파일은 지우지 않는다
        assert!(remove_user_copy_in(&l[0].0, &d, &|_: &Path| false).is_err());
        assert!(d.join("my-model.GGUF").is_file());
    }

    #[test]
    fn urls_pin_commit() {
        for e in &CATALOG {
            let u = download_url(e);
            assert!(u.starts_with("https://huggingface.co/"), "{u}");
            assert!(u.contains(&format!("/resolve/{}/", e.commit)), "{u}");
            assert_eq!(e.commit.len(), 40);
            assert!(e.commit.bytes().all(|b| b.is_ascii_hexdigit()));
            assert_eq!(e.sha256.len(), 64);
            assert!(e.sha256.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
            assert_eq!(file_name(&VoiceModel::catalog(e.id)), Some(e.file));
        }
        for e in &LANGID_CATALOG {
            assert!(download_url(e).contains(&format!("/resolve/{}/", e.commit)));
            assert_eq!((e.commit.len(), e.sha256.len()), (40, 64));
            assert!(!entries().any(|c| c.id == e.id || c.file == e.file), "인식 목록과 겹치지 않는다");
            assert_eq!(langid_entry(e.id).map(|x| x.file), Some(e.file));
            assert!(e.auto_gpu.is_none() && e.auto_cpu.is_none());
        }
    }

    #[test]
    fn install_state_partial_vs_full() {
        let (u, s) = (tmp("st-u"), tmp("st-s"));
        let dirs = vec![u.clone(), s.clone()];
        let m = VoiceModel::CohereTranscribe2Nano;
        let name = file_name(&m).unwrap();
        assert_eq!(install_state(&m, &dirs), InstallState::Missing);
        std::fs::write(part_path(&u.join(name), catalog_entry(&m).unwrap().sha256), b"12345").unwrap();
        assert_eq!(install_state(&m, &dirs), InstallState::Partial(5));
        std::fs::write(s.join(name), b"x").unwrap();
        assert_eq!(install_state(&m, &dirs), InstallState::InSystemDir(s.join(name)));
        std::fs::write(u.join(name), b"x").unwrap();
        assert_eq!(install_state(&m, &dirs), InstallState::InUserDir(u.join(name)));
        let _ = std::fs::remove_dir_all(&u);
        let _ = std::fs::remove_dir_all(&s);
    }

    #[test]
    fn remove_only_touches_user_dir_and_catalog() {
        let d = tmp("rm");
        let never = |_: &Path| false;
        let m = VoiceModel::CohereTranscribe2;
        let name = file_name(&m).unwrap();
        let sha = catalog_entry(&m).unwrap().sha256;
        std::fs::write(d.join(name), b"x").unwrap();
        std::fs::write(part_path(&d.join(name), sha), b"x").unwrap();
        std::fs::write(legacy_part_path(&d.join(name)), b"x").unwrap();
        std::fs::write(d.join("other.gguf"), b"x").unwrap();
        assert!(remove_user_copy_in(&m, &d, &never).unwrap());
        assert!(!d.join(name).exists() && !part_path(&d.join(name), sha).exists());
        assert!(!legacy_part_path(&d.join(name)).exists());
        assert!(!remove_user_copy_in(&m, &d, &never).unwrap());
        // Auto 는 거부하고 다른 파일도 그대로.
        assert!(remove_user_copy_in(&VoiceModel::Auto, &d, &never).is_err());
        assert!(d.join("other.gguf").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn remove_refuses_while_part_locked() {
        let d = tmp("rm-busy");
        let m = VoiceModel::CohereTranscribe2Nano;
        let name = file_name(&m).unwrap();
        let part = part_path(&d.join(name), catalog_entry(&m).unwrap().sha256);
        std::fs::write(d.join(name), b"x").unwrap();
        std::fs::write(&part, b"x").unwrap();
        let err = remove_user_copy_in(&m, &d, &|p: &Path| p == part.as_path()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
        assert!(part.exists() && d.join(name).exists(), "받는 중이면 아무것도 지우지 않는다");
        assert!(remove_user_copy_in(&m, &d, &|_: &Path| false).unwrap());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn part_name_pins_hash() {
        let p = part_path(Path::new("/m/a.gguf"), "ABCDEF0123456789");
        assert_eq!(p, PathBuf::from("/m/a.gguf.abcdef01.part"));
        assert_ne!(p, legacy_part_path(Path::new("/m/a.gguf")));
    }

    #[test]
    fn recommended_gpu_cohere2_cpu_qwen3() {
        let q = VoiceModel::catalog("qwen3-asr-0.6b");
        let w = VoiceModel::catalog("whisper-large-v3-turbo-ko-dysarthria");
        assert_eq!(recommended(true), VoiceModel::CohereTranscribe2);
        assert_eq!(recommended(false), q);
        assert_eq!(auto_order(true), [VoiceModel::CohereTranscribe2, q.clone(), w, VoiceModel::CohereTranscribe2Nano]);
        assert_eq!(auto_order(false), [q, VoiceModel::CohereTranscribe2Nano, VoiceModel::CohereTranscribe2]);
        // 자동 후보가 없는 엔진은 그 엔진의 첫 카탈로그 항목
        assert_eq!(recommended_for(false, VoiceEngine::SherpaOnnx).as_str(), "test-sherpa-multi");
    }

    #[test]
    fn uses_gpu_matrix() {
        use VoiceBackend::*;
        // 자동: 내장만이면 CPU, 별도 카드가 있으면 GPU
        assert!(!uses_gpu(Auto, true, false));
        assert!(uses_gpu(Auto, true, true));
        assert!(!uses_gpu(Auto, false, false));
        // 못 박은 GPU: 내장도 쓰고, 없으면 CPU
        assert!(uses_gpu(Gpu, true, false));
        assert!(!uses_gpu(Gpu, false, false));
        assert!(!uses_gpu(Cpu, true, true));
    }

    #[test]
    fn multi_file_model_state_and_remove() {
        let m = VoiceModel::catalog("test-sherpa-multi");
        let e = catalog_entry(&m).unwrap();
        let u = tmp("multi");
        let dirs = vec![u.clone()];
        let ed = entry_dir(e, &u);
        std::fs::create_dir_all(&ed).unwrap();
        assert_eq!(install_state(&m, &dirs), InstallState::Missing);
        std::fs::write(ed.join(e.file), b"123").unwrap();
        assert_eq!(install_state(&m, &dirs), InstallState::Partial(3), "주 파일만 있으면 아직 덜 받음");
        assert!(find_model(&dirs, &m).is_none());
        for f in e.extra_files {
            std::fs::write(ed.join(f.name), b"x").unwrap();
        }
        assert_eq!(install_state(&m, &dirs), InstallState::InUserDir(ed.join(e.file)));
        assert_eq!(entry_for_path(&ed.join(e.file)).map(|x| x.id), Some(e.id));
        assert!(entry_for_path(&u.join(e.file)).is_none(), "하위 폴더가 다르면 다른 파일");
        assert!(any_model_installed_in(&dirs));
        let lock = download_lock_path(e, &u).unwrap();
        std::fs::write(&lock, b"").unwrap();
        let err = remove_user_copy_in(&m, &u, &|p: &Path| p == lock.as_path()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::WouldBlock, "받는 중(잠금)이면 아무것도 안 지운다");
        assert!(ed.join(e.file).exists());
        assert!(remove_user_copy_in(&m, &u, &|_: &Path| false).unwrap());
        assert!(!ed.exists(), "빈 하위 폴더도 지운다(잠금 파일 포함)");
        assert_eq!(total_size(e), e.size + e.extra_files.iter().map(|f| f.size).sum::<u64>());
    }

    #[test]
    #[allow(non_snake_case)]
    fn engine_model_reconcile_and_available_recommendation() {
        let (Auto, TranscribeCpp, SherpaOnnx) = (VoiceEngine::Auto, VoiceEngine::TranscribeCpp, VoiceEngine::SherpaOnnx);
        let zip = VoiceModel::catalog("test-sherpa-multi");
        let c2 = VoiceModel::CohereTranscribe2;
        assert_eq!(model_for_engine(SherpaOnnx, &c2), VoiceModel::Auto);
        assert_eq!(model_for_engine(TranscribeCpp, &c2), c2);
        assert_eq!(model_for_engine(Auto, &zip), zip);
        assert_eq!(engine_for_model(TranscribeCpp, &zip), SherpaOnnx);
        assert_eq!(engine_for_model(Auto, &zip), Auto);
        assert_eq!(engine_for_model(SherpaOnnx, &VoiceModel::Auto), SherpaOnnx);
        let q = VoiceModel::catalog("qwen3-asr-0.6b");
        // sherpa 만 있는 설치본: sherpa 자동 후보가 없으니 전체 추천으로 내려간다
        assert_eq!(recommended_available(false, Auto, |e| e == SherpaOnnx), q);
        assert_eq!(recommended_available(false, Auto, |e| e == TranscribeCpp), q);
        assert_eq!(recommended_available(false, SherpaOnnx, |e| e == TranscribeCpp), zip, "후보가 없으면 엔진 추천");
    }
}
