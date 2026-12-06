//! 모델 파일 찾기 — 인자 → `~/.local/share/unim/models/` → `/usr/share/unim/models/`.
//! Windows: 인자 → `%LOCALAPPDATA%\unim\models\` → exe 옆 `models\`.
//! 모델은 패키지에 넣지 않는다(886MB). 없으면 안내만 한다(다운로드 동의창은 3~4단계).

use std::path::{Path, PathBuf};

use unim::config::VoiceModel;

/// 기본 모델 파일 이름(평가 2026-11-08 결정).
pub const DEFAULT_MODEL: &str = "whisper-large-v3-turbo-Q8_0.gguf";
/// whisper 구음장애 학습판.
pub const WHISPER_KO_DYS_MODEL: &str = "whisper-turbo-ko-dys-Q8_0.gguf";
/// Qwen3-ASR 0.6B 구음장애 학습판.
pub const QWEN_KO_DYS_MODEL: &str = "qwen3-asr-0.6b-ko-dys-Q8_0.gguf";
/// Qwen3-ASR 0.6B 기본판(Apache-2.0).
pub const QWEN_MODEL: &str = "qwen3-asr-0.6b-Q8_0.gguf";

/// 구체적 모델 → 파일 이름. `Auto` 는 파일이 없다.
pub fn file_name(m: VoiceModel) -> Option<&'static str> {
    match m {
        VoiceModel::Auto => None,
        VoiceModel::WhisperTurbo => Some(DEFAULT_MODEL),
        VoiceModel::WhisperTurboKoDys => Some(WHISPER_KO_DYS_MODEL),
        VoiceModel::Qwen3Asr06bKoDys => Some(QWEN_KO_DYS_MODEL),
        VoiceModel::Qwen3Asr06b => Some(QWEN_MODEL),
    }
}

/// 자동 선택의 후보 순서. GPU 면 whisper 구음장애 → whisper 기본 → Qwen 구음장애 → Qwen 기본,
/// CPU 면 Qwen 구음장애 → Qwen 기본 → whisper 구음장애 → whisper 기본.
fn auto_order(gpu: bool) -> [VoiceModel; 4] {
    if gpu {
        [
            VoiceModel::WhisperTurboKoDys,
            VoiceModel::WhisperTurbo,
            VoiceModel::Qwen3Asr06bKoDys,
            VoiceModel::Qwen3Asr06b,
        ]
    } else {
        [
            VoiceModel::Qwen3Asr06bKoDys,
            VoiceModel::Qwen3Asr06b,
            VoiceModel::WhisperTurboKoDys,
            VoiceModel::WhisperTurbo,
        ]
    }
}

/// 탐색 후보 디렉터리 (우선순위 순).
pub fn search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    // Windows 는 로밍(%APPDATA%)이 아닌 로컬(%LOCALAPPDATA%) — 886MB 모델이 로밍에 실리지 않게.
    #[cfg(windows)]
    let data = dirs::data_local_dir();
    #[cfg(not(windows))]
    let data = dirs::data_dir();
    if let Some(d) = data {
        dirs.push(d.join("unim").join("models"));
    }
    #[cfg(not(windows))]
    dirs.push(PathBuf::from("/usr/share/unim/models"));
    // Windows: 압축을 푼 폴더(exe 옆) 의 models\
    #[cfg(windows)]
    if let Some(d) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("models"))) {
        dirs.push(d);
    }
    dirs
}

/// 고른 모델 + 연산 장치로 모델 경로를 정한다. 돌려주는 `VoiceModel` 은 실제로 고른 구체적 모델.
/// `explicit`(`--model`)이 있으면 그 파일만 본다(이 경우 모델 id 는 `Auto` — 파일 이름으로 알 수 없다).
pub fn resolve_for(explicit: Option<&Path>, choice: VoiceModel, gpu: bool) -> Result<(PathBuf, VoiceModel), String> {
    resolve_for_in(explicit, choice, gpu, &search_dirs())
}

fn find(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    dirs.iter().map(|d| d.join(name)).find(|p| p.is_file())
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
    if let Some(name) = file_name(choice) {
        if let Some(p) = find(dirs, name) {
            return Ok((p, choice));
        }
        eprintln!(
            "unim-voice: 경고: 고른 모델 {} ({name}) 파일이 없어 자동 선택으로 내려간다",
            choice.as_str()
        );
    }
    let order = auto_order(gpu);
    for m in order {
        if let Some(p) = file_name(m).and_then(|n| find(dirs, n)) {
            return Ok((p, m));
        }
    }
    let names: Vec<&str> = order.iter().filter_map(|m| file_name(*m)).collect();
    let tried: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
    Err(format!(
        "음성 모델을 찾지 못했다 (찾아본 파일 이름: {}; 찾아본 곳: {}). \
         Hugging Face handy-computer/whisper-large-v3-turbo-gguf 에서 {DEFAULT_MODEL} 를 받아 \
         첫 번째 경로에 두거나 --model 로 지정한다.",
        names.join(", "),
        tried.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn nothing_found_lists_files_and_dirs() {
        let d = tmp("none");
        let dirs = vec![d.clone()];
        let e = resolve_for_in(None, VoiceModel::Auto, true, &dirs).unwrap_err();
        assert!(e.contains(QWEN_KO_DYS_MODEL) && e.contains(QWEN_MODEL) && e.contains(DEFAULT_MODEL) && e.contains(&d.display().to_string()), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
