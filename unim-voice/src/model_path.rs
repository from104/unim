//! 모델 파일 찾기 — 인자 → `~/.local/share/unim/models/` → `/usr/share/unim/models/`.
//! Windows: 인자 → `%LOCALAPPDATA%\unim\models\` → exe 옆 `models\`.
//! 모델은 패키지에 넣지 않는다(수백 MB) — 없으면 설정 앱·`unim-cli voice model download` 로 받는다
//! (동의 뒤 `unim-voice --download-model`, download.rs). 이름·폴더·순서는 `unim::voice_models` 가 정한다.

use std::path::{Path, PathBuf};

use unim::config::{VoiceEngine, VoiceModel};
use unim::voice_models::{auto_order_for, file_name, find_model, local_models, model_engine};

/// 탐색 후보 디렉터리 (우선순위 순).
pub fn search_dirs() -> Vec<PathBuf> {
    unim::voice_models::search_dirs()
}

/// 고른 엔진·모델 + 연산 장치로 모델 경로를 정한다. 돌려주는 `VoiceModel` 은 실제로 고른 구체적 모델.
/// `explicit`(`--model`)이 있으면 그 파일만 본다(이 경우 모델 id 는 `Auto` — 파일 이름으로 알 수 없다).
/// `engine` 은 자동 선택의 후보를 그 엔진으로 좁힌다(못 박은 모델은 그 모델의 엔진을 쓴다).
/// 이 바이너리에 없는 엔진(`engine::compiled`)의 모델은 못 박았어도 고르지 않고 자동으로 내려간다.
pub fn resolve_for(
    explicit: Option<&Path>,
    choice: &VoiceModel,
    engine: VoiceEngine,
    gpu: bool,
) -> Result<(PathBuf, VoiceModel), String> {
    resolve_for_in(explicit, choice, engine, gpu, &search_dirs(), &crate::engine::compiled())
}

/// 모델의 주 파일을 폴더 순서대로 찾는다(여러 파일 모델은 파일이 다 있어야 한다).
fn find(dirs: &[PathBuf], m: &VoiceModel) -> Option<PathBuf> {
    find_model(dirs, m)
}

fn resolve_for_in(
    explicit: Option<&Path>,
    choice: &VoiceModel,
    engine: VoiceEngine,
    gpu: bool,
    dirs: &[PathBuf],
    compiled: &[VoiceEngine],
) -> Result<(PathBuf, VoiceModel), String> {
    let runnable = |m: &VoiceModel| model_engine(m).is_some_and(|e| compiled.contains(&e));
    // 고를 모델이 없는 엔진(예: 옛 설정의 sherpa-onnx, `--engine` 인자)은 모든 엔진으로 넓힌다.
    let engine = if unim::voice_models::selectable_engines().contains(&engine) { engine } else { VoiceEngine::Auto };
    if let Some(p) = explicit {
        return if p.is_file() {
            Ok((p.to_path_buf(), VoiceModel::Auto))
        } else {
            Err(format!("모델 파일이 없다: {}", p.display()))
        };
    }
    if let Some(name) = file_name(choice) {
        if !runnable(choice) {
            eprintln!(
                "unim-voice: 경고: 고른 모델 {} 의 엔진이 이 설치본에 없어 자동 선택으로 내려간다",
                choice.as_str()
            );
        } else if let Some(p) = find(dirs, choice) {
            return Ok((p, choice.clone()));
        } else {
            eprintln!(
                "unim-voice: 경고: 고른 모델 {} ({name}) 파일이 없어 자동 선택으로 내려간다",
                choice.as_str()
            );
        }
    }
    let order: Vec<VoiceModel> = auto_order_for(gpu, engine).into_iter().filter(|m| runnable(m)).collect();
    for m in &order {
        if let Some(p) = find(dirs, m) {
            return Ok((p, m.clone()));
        }
    }
    // 카탈로그 후보가 없으면 사용자가 직접 넣은 파일(같은 엔진)이라도 쓴다.
    if let Some((m, p)) = local_models(dirs)
        .into_iter()
        .find(|(m, _)| runnable(m) && (engine == VoiceEngine::Auto || model_engine(m) == Some(engine)))
    {
        return Ok((p, m));
    }
    let names: Vec<&str> = order.iter().filter_map(file_name).collect();
    let tried: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
    Err(format!(
        "음성 모델이 없다 — 설정 앱 「음성 입력 → 인식 모델 받기」나 `unim-cli voice model download <id>` 로 받는다 \
         (엔진 {}; 찾아본 파일 이름: {}; 찾아본 곳: {})",
        engine.as_str(),
        names.join(", "),
        tried.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const COHERE_MODEL: &str = "cohere-transcribe-2.0-Q4_K_M.gguf";
    const NANO_MODEL: &str = "cohere-transcribe-2.0-nano-Q4_K_M.gguf";
    const ALL: &[VoiceEngine] = &[VoiceEngine::TranscribeCpp, VoiceEngine::SherpaOnnx];
    const TC_ONLY: &[VoiceEngine] = &[VoiceEngine::TranscribeCpp];

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("unim-voice-model-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn touch(d: &Path, n: &str) {
        std::fs::write(d.join(n), b"x").unwrap();
    }

    #[test]
    fn explicit_wins_and_must_exist() {
        let d = tmp("explicit");
        let dirs = vec![d.clone()];
        touch(&d, NANO_MODEL);
        let custom = d.join("custom.gguf");
        assert!(resolve_for_in(Some(&custom), &VoiceModel::Auto, VoiceEngine::Auto, true, &dirs, ALL).is_err());
        touch(&d, "custom.gguf");
        let (p, _) = resolve_for_in(Some(&custom), &VoiceModel::CohereTranscribe2, VoiceEngine::Auto, false, &dirs, ALL).unwrap();
        assert_eq!(p, custom);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn specific_choice_found_in_search_order() {
        let (a, b) = (tmp("spec-a"), tmp("spec-b"));
        let dirs = vec![a.clone(), b.clone()];
        touch(&b, COHERE_MODEL);
        let r = resolve_for_in(None, &VoiceModel::CohereTranscribe2, VoiceEngine::Auto, false, &dirs, ALL).unwrap();
        assert_eq!(r, (b.join(COHERE_MODEL), VoiceModel::CohereTranscribe2));
        touch(&a, COHERE_MODEL);
        let r = resolve_for_in(None, &VoiceModel::CohereTranscribe2, VoiceEngine::Auto, true, &dirs, ALL).unwrap();
        assert_eq!(r.0, a.join(COHERE_MODEL));
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn missing_specific_choice_falls_back_to_auto() {
        let d = tmp("fallback");
        let dirs = vec![d.clone()];
        touch(&d, NANO_MODEL);
        // Cohere 2.0 을 골랐지만 없음 → 자동 순서에서 Nano 가 잡힌다.
        let r = resolve_for_in(None, &VoiceModel::CohereTranscribe2, VoiceEngine::Auto, true, &dirs, ALL).unwrap();
        assert_eq!(r, (d.join(NANO_MODEL), VoiceModel::CohereTranscribe2Nano));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn auto_orders() {
        let d = tmp("auto");
        let dirs = vec![d.clone()];
        touch(&d, COHERE_MODEL);
        assert_eq!(resolve_for_in(None, &VoiceModel::Auto, VoiceEngine::Auto, true, &dirs, ALL).unwrap().1, VoiceModel::CohereTranscribe2);
        assert_eq!(resolve_for_in(None, &VoiceModel::Auto, VoiceEngine::Auto, false, &dirs, ALL).unwrap().1, VoiceModel::CohereTranscribe2);
        touch(&d, NANO_MODEL);
        assert_eq!(resolve_for_in(None, &VoiceModel::Auto, VoiceEngine::Auto, true, &dirs, ALL).unwrap().1, VoiceModel::CohereTranscribe2);
        assert_eq!(resolve_for_in(None, &VoiceModel::Auto, VoiceEngine::Auto, false, &dirs, ALL).unwrap().1, VoiceModel::CohereTranscribe2Nano);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn nothing_found_lists_files_and_dirs() {
        let d = tmp("none");
        let dirs = vec![d.clone()];
        let e = resolve_for_in(None, &VoiceModel::Auto, VoiceEngine::Auto, true, &dirs, ALL).unwrap_err();
        assert!(e.contains(COHERE_MODEL) && e.contains(NANO_MODEL) && e.contains(&d.display().to_string()), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn pinned_local_and_local_fallback() {
        let d = tmp("local");
        let dirs = vec![d.clone()];
        touch(&d, "mine.gguf");
        // 카탈로그 모델이 없으면 직접 넣은 파일로 내려간다
        let (p, m) = resolve_for_in(None, &VoiceModel::Auto, VoiceEngine::TranscribeCpp, true, &dirs, ALL).unwrap();
        assert_eq!((p, m.as_str()), (d.join("mine.gguf"), "local:mine.gguf"));
        // 못 박은 local: 모델
        let pick = VoiceModel::local("mine.gguf").unwrap();
        assert_eq!(resolve_for_in(None, &pick, VoiceEngine::Auto, false, &dirs, ALL).unwrap().1, pick);
        // 카탈로그 모델이 있으면 자동은 그쪽이 먼저
        touch(&d, NANO_MODEL);
        let r = resolve_for_in(None, &VoiceModel::Auto, VoiceEngine::Auto, false, &dirs, ALL).unwrap();
        assert_eq!(r.1, VoiceModel::CohereTranscribe2Nano);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn engine_missing_from_build_is_skipped() {
        // sherpa-onnx 만 든 빌드(카탈로그에 sherpa 모델은 없다): transcribe.cpp 모델은 자동으로도 못 박아도 못 쓴다.
        const SHERPA_ONLY: &[VoiceEngine] = &[VoiceEngine::SherpaOnnx];
        let d = tmp("notc");
        let dirs = vec![d.clone()];
        touch(&d, NANO_MODEL);
        assert_eq!(resolve_for_in(None, &VoiceModel::Auto, VoiceEngine::Auto, false, &dirs, ALL).unwrap().1, VoiceModel::CohereTranscribe2Nano);
        assert!(resolve_for_in(None, &VoiceModel::Auto, VoiceEngine::Auto, false, &dirs, SHERPA_ONLY).is_err());
        assert!(resolve_for_in(None, &VoiceModel::CohereTranscribe2Nano, VoiceEngine::Auto, false, &dirs, SHERPA_ONLY).is_err());
        // transcribe.cpp 만 든 빌드는 그대로 잡는다
        assert_eq!(resolve_for_in(None, &VoiceModel::Auto, VoiceEngine::Auto, false, &dirs, TC_ONLY).unwrap().1, VoiceModel::CohereTranscribe2Nano);
        // 배포 빌드의 카탈로그(unim-asr 시험 전용 항목이 없다): sherpa 모델은 없고, 권장은 모든 엔진의 권장으로 간다
        assert_eq!(unim::voice_models::catalog_for(VoiceEngine::SherpaOnnx).count(), 0);
        assert_eq!(unim::voice_models::recommended_for(false, VoiceEngine::SherpaOnnx).as_str(), "qwen3-asr-0.6b");
        assert_eq!(unim::voice_models::recommended_for(true, VoiceEngine::SherpaOnnx), VoiceModel::CohereTranscribe2);
        // 옛 설정의 sherpa-onnx 엔진(모델이 빠짐)은 모든 엔진으로 넓혀 잡는다
        assert_eq!(resolve_for_in(None, &VoiceModel::Auto, VoiceEngine::SherpaOnnx, false, &dirs, ALL).unwrap().1, VoiceModel::CohereTranscribe2Nano);
        let _ = std::fs::remove_dir_all(&d);
    }
}
