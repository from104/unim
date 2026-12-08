//! 모델 파일 찾기 — 인자 → `~/.local/share/unim/models/` → `/usr/share/unim/models/`.
//! Windows: 인자 → `%LOCALAPPDATA%\unim\models\` → exe 옆 `models\`.
//! 모델은 패키지에 넣지 않는다(수백 MB) — 없으면 설정 앱·`unim-cli voice model download` 로 받는다
//! (동의 뒤 `unim-voice --download-model`, download.rs). 이름·폴더·순서는 `unim::voice_models` 가 정한다.

use std::path::{Path, PathBuf};

use unim::config::VoiceModel;
use unim::voice_models::{auto_order, file_names};

/// 탐색 후보 디렉터리 (우선순위 순).
pub fn search_dirs() -> Vec<PathBuf> {
    unim::voice_models::search_dirs()
}

/// 고른 모델 + 연산 장치로 모델 경로를 정한다. 돌려주는 `VoiceModel` 은 실제로 고른 구체적 모델.
/// `explicit`(`--model`)이 있으면 그 파일만 본다(이 경우 모델 id 는 `Auto` — 파일 이름으로 알 수 없다).
pub fn resolve_for(explicit: Option<&Path>, choice: VoiceModel, gpu: bool) -> Result<(PathBuf, VoiceModel), String> {
    resolve_for_in(explicit, choice, gpu, &search_dirs())
}

/// 모델의 파일 이름들(옛 이름 포함)을 폴더 순서대로 찾는다.
fn find(dirs: &[PathBuf], m: VoiceModel) -> Option<PathBuf> {
    dirs.iter().find_map(|d| file_names(m).iter().map(|n| d.join(n)).find(|p| p.is_file()))
}

fn resolve_for_in(
    explicit: Option<&Path>,
    choice: VoiceModel,
    gpu: bool,
    dirs: &[PathBuf],
) -> Result<(PathBuf, VoiceModel), String> {
    if let Some(p) = explicit {
        return if p.is_file() {
            Ok((p.to_path_buf(), VoiceModel::Auto))
        } else {
            Err(format!("모델 파일이 없다: {}", p.display()))
        };
    }
    if let Some(name) = file_names(choice).first() {
        if let Some(p) = find(dirs, choice) {
            return Ok((p, choice));
        }
        eprintln!(
            "unim-voice: 경고: 고른 모델 {} ({name}) 파일이 없어 자동 선택으로 내려간다",
            choice.as_str()
        );
    }
    let order = auto_order(gpu);
    for m in order {
        if let Some(p) = find(dirs, m) {
            return Ok((p, m));
        }
    }
    let names: Vec<&str> = order.iter().filter_map(|m| file_names(*m).first().copied()).collect();
    let tried: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
    Err(format!(
        "음성 모델이 없다 — 설정 앱 「음성 입력 → 인식 모델 받기」나 `unim-cli voice model download <id>` 로 받는다 \
         (찾아본 파일 이름: {}; 찾아본 곳: {})",
        names.join(", "),
        tried.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT_MODEL: &str = "whisper-large-v3-turbo-Q8_0.gguf";
    const WHISPER_KO_DYS_MODEL: &str = "whisper-turbo-ko-dys-Q8_0.gguf";
    const QWEN_KO_DYS_MODEL: &str = "qwen3-asr-0.6b-ko-dys-Q8_0.gguf";
    const QWEN_MODEL: &str = "Qwen3-ASR-0.6B-Q8_0.gguf";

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
        touch(&d, QWEN_KO_DYS_MODEL);
        let custom = d.join("custom.gguf");
        assert!(resolve_for_in(Some(&custom), VoiceModel::Auto, true, &dirs).is_err());
        touch(&d, "custom.gguf");
        let (p, _) = resolve_for_in(Some(&custom), VoiceModel::WhisperTurbo, false, &dirs).unwrap();
        assert_eq!(p, custom);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn specific_choice_found_in_search_order() {
        let (a, b) = (tmp("spec-a"), tmp("spec-b"));
        let dirs = vec![a.clone(), b.clone()];
        touch(&b, WHISPER_KO_DYS_MODEL);
        let r = resolve_for_in(None, VoiceModel::WhisperTurboKoDys, false, &dirs).unwrap();
        assert_eq!(r, (b.join(WHISPER_KO_DYS_MODEL), VoiceModel::WhisperTurboKoDys));
        touch(&a, WHISPER_KO_DYS_MODEL);
        let r = resolve_for_in(None, VoiceModel::WhisperTurboKoDys, true, &dirs).unwrap();
        assert_eq!(r.0, a.join(WHISPER_KO_DYS_MODEL));
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn missing_specific_choice_falls_back_to_auto() {
        let d = tmp("fallback");
        let dirs = vec![d.clone()];
        touch(&d, DEFAULT_MODEL);
        // Qwen 을 골랐지만 없음 → CPU 자동 순서에서 whisper 기본이 잡힌다.
        let r = resolve_for_in(None, VoiceModel::Qwen3Asr06bKoDys, false, &dirs).unwrap();
        assert_eq!(r, (d.join(DEFAULT_MODEL), VoiceModel::WhisperTurbo));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn auto_gpu_order() {
        let d = tmp("auto-gpu");
        let dirs = vec![d.clone()];
        touch(&d, QWEN_MODEL);
        assert_eq!(resolve_for_in(None, VoiceModel::Auto, true, &dirs).unwrap().1, VoiceModel::Qwen3Asr06b);
        touch(&d, QWEN_KO_DYS_MODEL);
        assert_eq!(resolve_for_in(None, VoiceModel::Auto, true, &dirs).unwrap().1, VoiceModel::Qwen3Asr06bKoDys);
        touch(&d, DEFAULT_MODEL);
        assert_eq!(resolve_for_in(None, VoiceModel::Auto, true, &dirs).unwrap().1, VoiceModel::WhisperTurbo);
        touch(&d, WHISPER_KO_DYS_MODEL);
        assert_eq!(resolve_for_in(None, VoiceModel::Auto, true, &dirs).unwrap().1, VoiceModel::WhisperTurboKoDys);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn auto_cpu_order() {
        let d = tmp("auto-cpu");
        let dirs = vec![d.clone()];
        touch(&d, DEFAULT_MODEL);
        assert_eq!(resolve_for_in(None, VoiceModel::Auto, false, &dirs).unwrap().1, VoiceModel::WhisperTurbo);
        touch(&d, WHISPER_KO_DYS_MODEL);
        assert_eq!(resolve_for_in(None, VoiceModel::Auto, false, &dirs).unwrap().1, VoiceModel::WhisperTurboKoDys);
        touch(&d, QWEN_MODEL);
        assert_eq!(resolve_for_in(None, VoiceModel::Auto, false, &dirs).unwrap().1, VoiceModel::Qwen3Asr06b);
        touch(&d, QWEN_KO_DYS_MODEL);
        assert_eq!(resolve_for_in(None, VoiceModel::Auto, false, &dirs).unwrap().1, VoiceModel::Qwen3Asr06bKoDys);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn legacy_lowercase_qwen_name_still_found() {
        let d = tmp("legacy");
        let dirs = vec![d.clone()];
        touch(&d, "qwen3-asr-0.6b-Q8_0.gguf");
        let (path, model) = resolve_for_in(None, VoiceModel::Qwen3Asr06b, false, &dirs).unwrap();
        assert_eq!(model, VoiceModel::Qwen3Asr06b);
        // Windows 는 파일 이름 대소문자를 가리지 않아 정식 이름(대문자)으로 같은 파일을 찾는다.
        assert!(path.is_file(), "{path:?}");
        assert!(path.to_string_lossy().eq_ignore_ascii_case(&d.join("qwen3-asr-0.6b-Q8_0.gguf").to_string_lossy()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn nothing_found_lists_files_and_dirs() {
        let d = tmp("none");
        let dirs = vec![d.clone()];
        let e = resolve_for_in(None, VoiceModel::Auto, true, &dirs).unwrap_err();
        assert!(e.contains(QWEN_KO_DYS_MODEL) && e.contains(QWEN_MODEL) && e.contains(DEFAULT_MODEL) && e.contains(&d.display().to_string()), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
