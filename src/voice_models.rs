//! 음성 인식 모델 카탈로그·설치 상태 — unim-voice·CLI·설정 앱이 함께 읽는다.
//!
//! 모델 파일은 패키지에 넣지 않고(수백 MB) 사용자가 동의한 뒤 받는다(`unim-voice --download-model`).
//! 이 모듈은 std + `dirs` 만 쓴다 — HTTP·해시는 unim-voice 의 download.rs 에 있다.
//!
//! **받을 수 있는 모델은 [`CATALOG`] 의 공개 모델 둘뿐이다.** 구음장애 학습판(`*-ko-dys`)은 배포 보류
//! 중이라 카탈로그에도, 링크에도, 지우기 대상에도 넣지 않는다(`catalog_is_public_only` 시험이 지킨다).
//! 고정한 커밋·sha256·크기를 바꿀 때는 셋을 함께 갱신한다.

use std::io;
use std::path::{Path, PathBuf};

use crate::config::{VoiceBackend, VoiceModel};

/// 받을 수 있는 모델 한 건.
#[derive(Debug, Clone, Copy)]
pub struct CatalogEntry {
    pub id: VoiceModel,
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
}

/// 받을 수 있는 공개 모델(2026-12-08 Hugging Face API 로 확인한 값).
pub const CATALOG: [CatalogEntry; 2] = [
    CatalogEntry {
        id: VoiceModel::WhisperTurbo,
        title: "Whisper large-v3-turbo",
        repo: "handy-computer/whisper-large-v3-turbo-gguf",
        commit: "18ada752005f5fddef499256f9a458d0b37a203a",
        file: "whisper-large-v3-turbo-Q8_0.gguf",
        size: 886_381_728,
        sha256: "257aa7ec9121c22c167d5e2c49e3e76b4ba0e6e27ebc13074eba0a80f8190220",
        license: "MIT",
        page_url: "https://huggingface.co/handy-computer/whisper-large-v3-turbo-gguf",
    },
    CatalogEntry {
        id: VoiceModel::Qwen3Asr06b,
        title: "Qwen3-ASR 0.6B",
        repo: "handy-computer/Qwen3-ASR-0.6B-gguf",
        commit: "7e7c69a577fa2725dfedbe34b5e999336e30a19b",
        file: "Qwen3-ASR-0.6B-Q8_0.gguf",
        size: 850_423_456,
        sha256: "f081b2d5e23bd669d92cc331d722a8a0681943b8e6f34b48996fd5c319b5acd8",
        license: "Apache-2.0",
        page_url: "https://huggingface.co/handy-computer/Qwen3-ASR-0.6B-gguf",
    },
];

/// 받을 수 있는 모델이면 그 항목. `Auto`·구음장애 학습판은 `None`.
pub fn catalog_entry(m: VoiceModel) -> Option<&'static CatalogEntry> {
    CATALOG.iter().find(|e| e.id == m)
}

/// 내려받을 주소 — 커밋을 고정한다.
pub fn download_url(e: &CatalogEntry) -> String {
    format!("https://huggingface.co/{}/resolve/{}/{}", e.repo, e.commit, e.file)
}

/// 모델 → 찾아볼 파일 이름들(첫째가 기본 이름). `Auto` 는 빈 목록.
/// Qwen 기본판은 예전 개발용 소문자 이름도 받아준다(NTFS 에서는 어차피 같은 파일).
pub fn file_names(m: VoiceModel) -> &'static [&'static str] {
    match m {
        VoiceModel::Auto => &[],
        VoiceModel::WhisperTurbo => &["whisper-large-v3-turbo-Q8_0.gguf"],
        VoiceModel::WhisperTurboKoDys => &["whisper-turbo-ko-dys-Q8_0.gguf"],
        VoiceModel::Qwen3Asr06bKoDys => &["qwen3-asr-0.6b-ko-dys-Q8_0.gguf"],
        VoiceModel::Qwen3Asr06b => &["Qwen3-ASR-0.6B-Q8_0.gguf", "qwen3-asr-0.6b-Q8_0.gguf"],
    }
}

/// 자동 선택의 후보 순서. GPU 면 whisper 구음장애 → whisper 기본 → Qwen 구음장애 → Qwen 기본,
/// CPU 면 Qwen 구음장애 → Qwen 기본 → whisper 구음장애 → whisper 기본.
pub fn auto_order(gpu: bool) -> [VoiceModel; 4] {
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

/// 실제로 GPU 를 쓰는가. 자동이면 **별도** 그래픽카드가 있을 때만 쓴다(내장 그래픽은 CPU 보다 느렸다 —
/// 회사 PC UHD 630, whisper RTF CPU 0.89~1.30 대 Vulkan 1.84~2.87, 2026-12-02). GPU 로 못 박았으면
/// 내장 그래픽도 쓰고, 장치가 아예 없으면 CPU 다.
pub fn uses_gpu(backend: VoiceBackend, any_gpu: bool, any_discrete: bool) -> bool {
    match backend {
        VoiceBackend::Auto => any_discrete,
        VoiceBackend::Gpu => any_gpu,
        VoiceBackend::Cpu => false,
    }
}

/// 이 장치에 권장하는 받을 수 있는 모델 — `auto_order` 에서 카탈로그에 있는 첫 항목
/// (GPU: Whisper, CPU: Qwen).
pub fn recommended(gpu: bool) -> VoiceModel {
    auto_order(gpu)
        .into_iter()
        .find(|m| catalog_entry(*m).is_some())
        .unwrap_or(VoiceModel::WhisperTurbo)
}

/// 사용자 모델 폴더 — Linux `~/.local/share/unim/models`, Windows `%LOCALAPPDATA%\unim\models`
/// (로밍에 수백 MB 가 실리지 않게 로컬).
pub fn user_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let data = dirs::data_local_dir();
    #[cfg(not(windows))]
    let data = dirs::data_dir();
    data.map(|d| d.join("unim").join("models"))
}

/// 시스템(읽기 전용) 모델 폴더들 — 받기·지우기 대상이 아니다.
pub fn system_dirs() -> Vec<PathBuf> {
    #[cfg(not(windows))]
    {
        vec![PathBuf::from("/usr/share/unim/models")]
    }
    #[cfg(windows)]
    {
        Vec::new()
    }
}

/// 찾아볼 모든 폴더(우선순위 순): 사용자 → 시스템 → (Windows) exe 옆 `models\`.
pub fn search_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = user_dir().into_iter().collect();
    v.extend(system_dirs());
    #[cfg(windows)]
    if let Some(d) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("models"))) {
        v.push(d);
    }
    v
}

/// `<파일>.<sha256 앞 8자>.part` — 받는 중인 파일. 모델 찾기는 이 이름을 무시한다.
/// 이름에 고정 해시를 넣어 두면 나중에 카탈로그의 커밋·해시가 바뀌어도 옛 조각을 이어받거나 받아들이지 않는다.
pub fn part_path(final_path: &Path, sha256: &str) -> PathBuf {
    let mut s = final_path.as_os_str().to_owned();
    s.push(format!(".{}.part", sha256.get(..8).unwrap_or(sha256).to_ascii_lowercase()));
    PathBuf::from(s)
}

/// 해시 없는 옛 이름 `<파일>.part` — 지울 때만 쓴다(0.5.0 시험판이 남겼을 수 있다).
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
pub fn install_state(m: VoiceModel, dirs: &[PathBuf]) -> InstallState {
    let names = file_names(m);
    for (i, d) in dirs.iter().enumerate() {
        for n in names {
            let p = d.join(n);
            if p.is_file() {
                return if i == 0 { InstallState::InUserDir(p) } else { InstallState::InSystemDir(p) };
            }
        }
    }
    if let (Some(d), Some(n), Some(e)) = (dirs.first(), names.first(), catalog_entry(m)) {
        if let Ok(md) = std::fs::metadata(part_path(&d.join(n), e.sha256)) {
            if md.is_file() && md.len() > 0 {
                return InstallState::Partial(md.len());
            }
        }
    }
    InstallState::Missing
}

/// 기본 폴더들로 본 설치 상태.
pub fn install_state_default(m: VoiceModel) -> InstallState {
    install_state(m, &search_dirs())
}

/// 어느 모델이든(구음장애 학습판 파일 포함) 하나라도 설치돼 있는가 — "모델이 없다" 안내 판정용.
pub fn any_model_installed() -> bool {
    let dirs = search_dirs();
    [
        VoiceModel::WhisperTurbo,
        VoiceModel::WhisperTurboKoDys,
        VoiceModel::Qwen3Asr06bKoDys,
        VoiceModel::Qwen3Asr06b,
    ]
    .into_iter()
    .any(|m| file_names(m).iter().any(|n| dirs.iter().any(|d| d.join(n).is_file())))
}

/// 사용자 폴더의 모델 파일과 `.part` 를 지운다. 지운 게 있으면 `true`.
/// 카탈로그에 없는 모델(`Auto`·구음장애 학습판)은 거부한다 — 시스템 폴더는 건드리지 않는다.
/// `busy(part)` 가 `true` 인 `.part`(다른 프로세스가 받는 중)가 하나라도 있으면 아무것도 지우지 않고
/// `ErrorKind::WouldBlock` 으로 거절한다. 잠금 검사는 코어에 의존성을 늘리지 않으려고 부르는 쪽이 넘긴다
/// (`unim_gui_common::voice_model_download::remove_model`).
pub fn remove_user_copy(m: VoiceModel, busy: &dyn Fn(&Path) -> bool) -> io::Result<bool> {
    match user_dir() {
        Some(d) => remove_user_copy_in(m, &d, busy),
        None => Ok(false),
    }
}

fn remove_user_copy_in(m: VoiceModel, dir: &Path, busy: &dyn Fn(&Path) -> bool) -> io::Result<bool> {
    let Some(entry) = catalog_entry(m) else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "받을 수 있는 모델이 아니다"));
    };
    // 먼저 전부 확인한다 — 받는 중이면 모델 파일도 건드리지 않는다.
    let mut targets = Vec::new();
    for n in file_names(m) {
        let f = dir.join(n);
        let parts = [part_path(&f, entry.sha256), legacy_part_path(&f)];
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
    fn catalog_is_public_only() {
        for e in &CATALOG {
            for s in [e.title, e.repo, e.file, e.page_url, e.id.as_str(), &download_url(e)] {
                assert!(!s.contains("ko-dys"), "{s}");
            }
        }
        assert!(catalog_entry(VoiceModel::WhisperTurboKoDys).is_none());
        assert!(catalog_entry(VoiceModel::Qwen3Asr06bKoDys).is_none());
        assert!(catalog_entry(VoiceModel::Auto).is_none());
        assert_eq!(CATALOG.len(), 2);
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
            assert_eq!(file_names(e.id)[0], e.file);
        }
    }

    #[test]
    fn qwen_legacy_name_accepted() {
        let d = tmp("legacy");
        let dirs = vec![d.clone()];
        std::fs::write(d.join("qwen3-asr-0.6b-Q8_0.gguf"), b"x").unwrap();
        // Windows 는 파일 이름 대소문자를 가리지 않아 정식 이름(대문자)으로 같은 파일을 찾는다.
        match install_state(VoiceModel::Qwen3Asr06b, &dirs) {
            InstallState::InUserDir(p) => {
                assert!(p.is_file(), "{p:?}");
                assert!(p.to_string_lossy().eq_ignore_ascii_case(&d.join("qwen3-asr-0.6b-Q8_0.gguf").to_string_lossy()));
            }
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn install_state_partial_vs_full() {
        let (u, s) = (tmp("st-u"), tmp("st-s"));
        let dirs = vec![u.clone(), s.clone()];
        let m = VoiceModel::WhisperTurbo;
        let name = file_names(m)[0];
        assert_eq!(install_state(m, &dirs), InstallState::Missing);
        std::fs::write(part_path(&u.join(name), catalog_entry(m).unwrap().sha256), b"12345").unwrap();
        assert_eq!(install_state(m, &dirs), InstallState::Partial(5));
        std::fs::write(s.join(name), b"x").unwrap();
        assert_eq!(install_state(m, &dirs), InstallState::InSystemDir(s.join(name)));
        std::fs::write(u.join(name), b"x").unwrap();
        assert_eq!(install_state(m, &dirs), InstallState::InUserDir(u.join(name)));
        let _ = std::fs::remove_dir_all(&u);
        let _ = std::fs::remove_dir_all(&s);
    }

    #[test]
    fn remove_only_touches_user_dir_and_catalog() {
        let d = tmp("rm");
        let never = |_: &Path| false;
        let q = file_names(VoiceModel::Qwen3Asr06b);
        let sha = catalog_entry(VoiceModel::Qwen3Asr06b).unwrap().sha256;
        std::fs::write(d.join(q[0]), b"x").unwrap();
        std::fs::write(part_path(&d.join(q[1]), sha), b"x").unwrap();
        std::fs::write(legacy_part_path(&d.join(q[0])), b"x").unwrap();
        let dys = file_names(VoiceModel::Qwen3Asr06bKoDys)[0];
        std::fs::write(d.join(dys), b"x").unwrap();
        std::fs::write(d.join("other.gguf"), b"x").unwrap();
        assert!(remove_user_copy_in(VoiceModel::Qwen3Asr06b, &d, &never).unwrap());
        assert!(!d.join(q[0]).exists() && !part_path(&d.join(q[1]), sha).exists());
        assert!(!legacy_part_path(&d.join(q[0])).exists());
        assert!(!remove_user_copy_in(VoiceModel::Qwen3Asr06b, &d, &never).unwrap());
        // 구음장애 학습판·Auto 는 거부하고 파일도 그대로.
        assert!(remove_user_copy_in(VoiceModel::Qwen3Asr06bKoDys, &d, &never).is_err());
        assert!(remove_user_copy_in(VoiceModel::Auto, &d, &never).is_err());
        assert!(d.join(dys).exists() && d.join("other.gguf").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn remove_refuses_while_part_locked() {
        let d = tmp("rm-busy");
        let m = VoiceModel::WhisperTurbo;
        let name = file_names(m)[0];
        let part = part_path(&d.join(name), catalog_entry(m).unwrap().sha256);
        std::fs::write(d.join(name), b"x").unwrap();
        std::fs::write(&part, b"x").unwrap();
        let err = remove_user_copy_in(m, &d, &|p: &Path| p == part.as_path()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
        assert!(part.exists() && d.join(name).exists(), "받는 중이면 아무것도 지우지 않는다");
        assert!(remove_user_copy_in(m, &d, &|_: &Path| false).unwrap());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn part_name_pins_hash() {
        let p = part_path(Path::new("/m/a.gguf"), "ABCDEF0123456789");
        assert_eq!(p, PathBuf::from("/m/a.gguf.abcdef01.part"));
        assert_ne!(p, legacy_part_path(Path::new("/m/a.gguf")));
    }

    #[test]
    fn recommended_gpu_whisper_cpu_qwen() {
        assert_eq!(recommended(true), VoiceModel::WhisperTurbo);
        assert_eq!(recommended(false), VoiceModel::Qwen3Asr06b);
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
}
