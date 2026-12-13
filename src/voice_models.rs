//! 음성 인식 모델 카탈로그·설치 상태 — unim-voice·CLI·설정 앱이 함께 읽는다.
//!
//! 모델 파일은 패키지에 넣지 않고(수백 MB) 사용자가 동의한 뒤 받는다(`unim-voice --download-model`).
//! 이 모듈은 std + `dirs` 만 쓴다 — HTTP·해시는 unim-voice 의 download.rs 에 있다.
//!
//! **받을 수 있는 모델은 [`CATALOG`] 의 Cohere Transcribe 2.0 두 가지(Q4_K_M)뿐이다.**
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

/// 받을 수 있는 모델(2026-12-10 Hugging Face API 로 확인한 값).
pub const CATALOG: [CatalogEntry; 2] = [
    CatalogEntry {
        id: VoiceModel::CohereTranscribe2,
        title: "Cohere Transcribe 2.0",
        repo: "handy-computer/cohere-transcribe-2.0-gguf",
        commit: "c5ee570b152bafdede71a08da15a10526d889209",
        file: "cohere-transcribe-2.0-Q4_K_M.gguf",
        size: 1_404_711_296,
        sha256: "27ce7f9d9a69bf00353e8d69a17a4a79f070fad993a3e836ab76514589da8890",
        license: "Apache-2.0",
        page_url: "https://huggingface.co/handy-computer/cohere-transcribe-2.0-gguf",
    },
    CatalogEntry {
        id: VoiceModel::CohereTranscribe2Nano,
        title: "Cohere Transcribe 2.0 Nano",
        repo: "handy-computer/cohere-transcribe-2.0-nano-gguf",
        commit: "e964315c3683c5c767418452ccce0819f455ac11",
        file: "cohere-transcribe-2.0-nano-Q4_K_M.gguf",
        size: 334_728_224,
        sha256: "96685bb54510d43e6cd7c729d02931a232466721cc4de3cec5d5d4f3438bcf81",
        license: "Apache-2.0",
        page_url: "https://huggingface.co/handy-computer/cohere-transcribe-2.0-nano-gguf",
    },
];

/// 받을 수 있는 모델이면 그 항목. `Auto` 는 `None`.
pub fn catalog_entry(m: VoiceModel) -> Option<&'static CatalogEntry> {
    CATALOG.iter().find(|e| e.id == m)
}

/// 내려받을 주소 — 커밋을 고정한다.
pub fn download_url(e: &CatalogEntry) -> String {
    format!("https://huggingface.co/{}/resolve/{}/{}", e.repo, e.commit, e.file)
}

/// 모델 → 찾아볼 파일 이름들(첫째가 기본 이름). `Auto` 는 빈 목록.
pub fn file_names(m: VoiceModel) -> &'static [&'static str] {
    match m {
        VoiceModel::Auto => &[],
        VoiceModel::CohereTranscribe2 => &["cohere-transcribe-2.0-Q4_K_M.gguf"],
        VoiceModel::CohereTranscribe2Nano => &["cohere-transcribe-2.0-nano-Q4_K_M.gguf"],
    }
}

/// 자동 선택의 후보 순서. GPU 면 Cohere 2.0 → Nano, CPU 면 Nano → Cohere 2.0.
pub fn auto_order(gpu: bool) -> [VoiceModel; 2] {
    if gpu {
        [VoiceModel::CohereTranscribe2, VoiceModel::CohereTranscribe2Nano]
    } else {
        [VoiceModel::CohereTranscribe2Nano, VoiceModel::CohereTranscribe2]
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
/// (GPU: Cohere 2.0, CPU: Cohere Nano).
pub fn recommended(gpu: bool) -> VoiceModel {
    auto_order(gpu)
        .into_iter()
        .find(|m| catalog_entry(*m).is_some())
        .unwrap_or(VoiceModel::CohereTranscribe2)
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

/// 어느 모델이든 하나라도 설치돼 있는가 — "모델이 없다" 안내 판정용.
pub fn any_model_installed() -> bool {
    let dirs = search_dirs();
    CATALOG
        .iter()
        .any(|e| file_names(e.id).iter().any(|n| dirs.iter().any(|d| d.join(n).is_file())))
}

/// 사용자 폴더의 모델 파일과 `.part` 를 지운다. 지운 게 있으면 `true`.
/// 카탈로그에 없는 모델(`Auto`)은 거부한다 — 시스템 폴더는 건드리지 않는다.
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
    fn catalog_has_two_cohere_entries() {
        assert_eq!(CATALOG.len(), 2);
        assert!(catalog_entry(VoiceModel::Auto).is_none());
        assert_eq!(CATALOG[0].size, 1_404_711_296);
        assert_eq!(CATALOG[1].size, 334_728_224);
        for e in &CATALOG {
            assert!(e.file.ends_with("-Q4_K_M.gguf"), "{}", e.file);
            assert_eq!(e.license, "Apache-2.0");
        }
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
    fn install_state_partial_vs_full() {
        let (u, s) = (tmp("st-u"), tmp("st-s"));
        let dirs = vec![u.clone(), s.clone()];
        let m = VoiceModel::CohereTranscribe2Nano;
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
        let m = VoiceModel::CohereTranscribe2;
        let name = file_names(m)[0];
        let sha = catalog_entry(m).unwrap().sha256;
        std::fs::write(d.join(name), b"x").unwrap();
        std::fs::write(part_path(&d.join(name), sha), b"x").unwrap();
        std::fs::write(legacy_part_path(&d.join(name)), b"x").unwrap();
        std::fs::write(d.join("other.gguf"), b"x").unwrap();
        assert!(remove_user_copy_in(m, &d, &never).unwrap());
        assert!(!d.join(name).exists() && !part_path(&d.join(name), sha).exists());
        assert!(!legacy_part_path(&d.join(name)).exists());
        assert!(!remove_user_copy_in(m, &d, &never).unwrap());
        // Auto 는 거부하고 다른 파일도 그대로.
        assert!(remove_user_copy_in(VoiceModel::Auto, &d, &never).is_err());
        assert!(d.join("other.gguf").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn remove_refuses_while_part_locked() {
        let d = tmp("rm-busy");
        let m = VoiceModel::CohereTranscribe2Nano;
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
    fn recommended_gpu_cohere2_cpu_nano() {
        assert_eq!(recommended(true), VoiceModel::CohereTranscribe2);
        assert_eq!(auto_order(true), [VoiceModel::CohereTranscribe2, VoiceModel::CohereTranscribe2Nano]);
        assert_eq!(auto_order(false), [VoiceModel::CohereTranscribe2Nano, VoiceModel::CohereTranscribe2]);
        assert_eq!(recommended(false), VoiceModel::CohereTranscribe2Nano);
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
