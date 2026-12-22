//! 음성 입력 연산 장치 조사 — 이 컴퓨터에 GPU 가 있는지.
//!
//! `unim-voice --list-devices` 를 자식 프로세스로 돌려 GPU 줄(`gpu\t<종류>\t<이름>`)만 읽는다.
//! 설정 화면이 "GPU 없음"을 **확인했을 때만** 연산 장치 행을 막고, 바이너리가 없거나 시간 초과·실패는
//! `Unknown`(막지 않음)으로 본다. 느릴 수 있으니(Vulkan 초기화) UI 스레드에서 부르지 말 것 —
//! [`probe_async`] 가 백그라운드 스레드에서 돌려 결과를 콜백으로 준다.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// 조사 제한 시간.
const TIMEOUT: Duration = Duration::from_secs(3);

/// 장치 한 대.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuInfo {
    /// 종류(`vulkan` 등)
    pub kind: String,
    /// 사람이 읽는 이름 (예: `NVIDIA GeForce RTX 5060 Ti`)
    pub name: String,
}

/// 조사 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuProbe {
    /// GPU 있음 (비어 있지 않음, 첫 번째가 대표)
    Found(Vec<GpuInfo>),
    /// GPU 없음이 확인됨 — 연산 장치 설정을 막는다
    None,
    /// 확인 못 함(바이너리 없음·시간 초과·실패) — 막지 않는다
    Unknown,
}

impl GpuProbe {
    /// 설정 행을 막아야 하는가 (GPU 없음이 **확인**된 경우만).
    #[must_use]
    pub fn blocks_setting(&self) -> bool {
        matches!(self, Self::None)
    }
    /// 대표(첫 번째) GPU 이름.
    #[must_use]
    pub fn first_name(&self) -> Option<&str> {
        match self {
            Self::Found(v) => v.first().map(|g| g.name.as_str()),
            _ => None,
        }
    }
}

/// `--list-devices` 출력을 해석한다. `gpu\t종류\t이름` 이 아닌 줄은 무시한다.
#[must_use]
pub fn parse_gpu_lines(out: &str) -> Vec<GpuInfo> {
    out.lines()
        .filter_map(|line| {
            let mut it = line.splitn(3, '\t');
            if it.next()? != "gpu" {
                return None;
            }
            let kind = it.next()?.trim().to_string();
            let name = it.next()?.trim().to_string();
            (!name.is_empty()).then_some(GpuInfo { kind, name })
        })
        .collect()
}

/// `auto\tgpu|cpu` 줄 — 연산 장치가 "자동"일 때 실제로 쓸 장치. 줄이 없거나(옛 unim-voice) 값이 이상하면 `None`.
#[must_use]
pub fn parse_auto_line(out: &str) -> Option<bool> {
    out.lines().find_map(|line| {
        let mut it = line.split('\t');
        if it.next()? != "auto" {
            return None;
        }
        match it.next()?.trim() {
            "gpu" => Some(true),
            "cpu" => Some(false),
            _ => None,
        }
    })
}

/// `engine\t<id>` 줄 — 이 `unim-voice` 에 든 인식 엔진. 줄이 하나도 없으면 엔진 줄을 내기 전 버전
/// (0.5.0 이하)이라 transcribe-cpp 하나뿐이다. 모르는 id 는 버린다(엔진 줄이 있는데 아는 것이 없으면 빈 목록).
pub fn parse_engine_lines(out: &str) -> Vec<unim::config::VoiceEngine> {
    use unim::config::VoiceEngine;
    if !out.lines().any(|l| l.starts_with("engine\t")) {
        return vec![VoiceEngine::TranscribeCpp];
    }
    out.lines()
        .filter_map(|line| line.strip_prefix("engine\t"))
        .filter_map(VoiceEngine::parse)
        .filter(|e| *e != VoiceEngine::Auto)
        .collect()
}

/// 장치 조사 결과 전체 — GPU 목록과 "자동일 때 쓸 장치".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceProbe {
    pub gpu: GpuProbe,
    /// 연산 장치가 자동일 때 GPU 를 쓰는가(별도 그래픽카드가 있을 때만 참). `unim-voice` 가 `auto` 줄을 안
    /// 내는 옛 버전이거나 조사 실패면 `None` — 그때는 GPU 줄이 있으면 GPU 로 본다([`DeviceProbe::auto_uses_gpu`]).
    pub auto_gpu: Option<bool>,
    /// 설치된 `unim-voice` 에 든 인식 엔진. 조사 실패면 `None`(아무것도 숨기지 않는다).
    pub engines: Option<Vec<unim::config::VoiceEngine>>,
}

impl DeviceProbe {
    /// 자동일 때 GPU 를 쓰는가 — `auto` 줄이 없으면 GPU 가 있는지로 대신한다.
    #[must_use]
    pub fn auto_uses_gpu(&self) -> bool {
        self.auto_gpu.unwrap_or(matches!(self.gpu, GpuProbe::Found(_)))
    }
    /// 이 엔진을 쓸 수 있는가 — 조사 실패면 참(막지 않는다).
    #[must_use]
    pub fn has_engine(&self, e: unim::config::VoiceEngine) -> bool {
        match &self.engines {
            Some(v) => v.contains(&e),
            None => true,
        }
    }
}

/// 막는 조사(최대 약 3초). UI 스레드에서 부르지 말 것.
#[must_use]
pub fn probe() -> GpuProbe {
    probe_full().gpu
}

/// [`probe`] 와 같되 `auto` 줄도 돌려준다. 막는 조사 — UI 스레드에서 부르지 말 것.
#[must_use]
pub fn probe_full() -> DeviceProbe {
    let unknown = DeviceProbe { gpu: GpuProbe::Unknown, auto_gpu: None, engines: None };
    let Ok(mut child) = voice_command()
        .arg("--list-devices")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return unknown;
    };
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() < TIMEOUT => std::thread::sleep(Duration::from_millis(30)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return unknown;
            }
        }
    };
    if !status.success() {
        return unknown;
    }
    let mut out = String::new();
    if let Some(mut so) = child.stdout.take() {
        if so.read_to_string(&mut out).is_err() {
            return unknown;
        }
    }
    let gpus = parse_gpu_lines(&out);
    let gpu = if gpus.is_empty() { GpuProbe::None } else { GpuProbe::Found(gpus) };
    DeviceProbe { gpu, auto_gpu: parse_auto_line(&out), engines: Some(parse_engine_lines(&out)) }
}

/// 백그라운드 스레드에서 [`probe_full`] 을 돌리고 `done` 을 **그 스레드에서** 부른다.
pub fn probe_full_async(done: impl FnOnce(DeviceProbe) + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("unim-voice-probe-devices".into())
        .spawn(move || done(probe_full()));
}

/// 백그라운드 스레드에서 [`probe`] 를 돌리고 `done` 을 **그 스레드에서** 부른다.
/// 호출한 쪽은 UI 갱신을 자기 툴킷의 메인 스레드로 넘겨야 한다.
pub fn probe_async(done: impl FnOnce(GpuProbe) + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("unim-voice-probe-gpu".into())
        .spawn(move || done(probe()));
}

// ───────────────────────── unim-voice 실행 파일 찾기 ─────────────────────────

/// `unim-voice` 실행 파일의 위치. 못 찾으면 `None`(음성 모듈이 설치돼 있지 않다).
///
/// - Unix: `PATH` 의 실행 권한이 있는 `unim-voice`.
/// - Windows: ① HKLM `SOFTWARE\atit.org\UNIM\Voice\InstallDir`(음성 MSI 가 기록; 64·32비트 보기 둘 다)
///   ② 이 실행 파일 옆 `voice\` ③ `PATH`.
#[must_use]
pub fn voice_exe_path() -> Option<std::path::PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::env::var_os("PATH").and_then(|p| {
            std::env::split_paths(&p)
                .map(|d| d.join("unim-voice"))
                .find(|f| {
                    std::fs::metadata(f)
                        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                })
        })
    }
    #[cfg(windows)]
    {
        let exe = "unim-voice.exe";
        let mut cands = Vec::new();
        if let Some(dir) = win::voice_install_dir() {
            cands.push(dir.join(exe));
        }
        if let Some(dir) = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        {
            cands.push(dir.join("voice").join(exe));
        }
        if let Some(found) = cands.into_iter().find(|c| c.is_file()) {
            return Some(found);
        }
        std::env::var_os("PATH").and_then(|p| {
            std::env::split_paths(&p)
                .map(|d| d.join(exe))
                .find(|f| f.is_file())
        })
    }
}

/// `unim-voice` 를 띄울 [`Command`]. 못 찾아도 PATH 이름으로 만든다(띄우면 `NotFound` 로 실패 — 기존 동작).
/// Windows 에서는 콘솔 창이 깜빡이지 않게 `CREATE_NO_WINDOW` 를 건다.
#[must_use]
pub fn voice_command() -> Command {
    let cmd = match voice_exe_path() {
        Some(p) => Command::new(p),
        None => Command::new(if cfg!(windows) {
            "unim-voice.exe"
        } else {
            "unim-voice"
        }),
    };
    #[cfg(windows)]
    let mut cmd = cmd;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

#[cfg(windows)]
mod win {
    use windows::core::w;
    use windows::Win32::System::Registry::{
        RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6432KEY,
        RRF_SUBKEY_WOW6464KEY,
    };

    /// HKLM `SOFTWARE\atit.org\UNIM\Voice` 의 `InstallDir`. 64비트 보기를 먼저, 없으면 32비트 보기.
    pub fn voice_install_dir() -> Option<std::path::PathBuf> {
        for view in [RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY] {
            let mut buf = [0u16; 520];
            let mut size: u32 = (buf.len() * std::mem::size_of::<u16>()) as u32;
            // SAFETY: 읽기 전용 조회. 버퍼 크기는 바이트 단위로 정확히 넘긴다.
            let rc = unsafe {
                RegGetValueW(
                    HKEY_LOCAL_MACHINE,
                    w!("SOFTWARE\\atit.org\\UNIM\\Voice"),
                    w!("InstallDir"),
                    RRF_RT_REG_SZ | view,
                    None,
                    Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
                    Some(&mut size),
                )
            };
            if rc.is_ok() {
                let n = (size as usize / 2).saturating_sub(1);
                let s = String::from_utf16_lossy(&buf[..n]);
                if !s.is_empty() {
                    return Some(std::path::PathBuf::from(s));
                }
            }
        }
        None
    }
}

// ───────────────────────── 마이크 목록(Windows) ─────────────────────────

/// `unim-voice --list-mics` 의 마이크 한 대.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicDevice {
    /// `engine.voice.microphone` 에 저장되는 값(장치 ID).
    pub id: String,
    /// 사용자에게 보이는 이름.
    pub name: String,
    /// 시스템 기본 장치인가.
    pub is_default: bool,
}

/// `id<TAB>name<TAB>default(0|1)` 줄들을 읽는다. 열이 모자란 줄·빈 id 는 건너뛴다.
#[must_use]
pub fn parse_mic_lines(out: &str) -> Vec<MicDevice> {
    out.lines()
        .filter_map(|l| {
            let mut it = l.trim_end_matches('\r').split('\t');
            let id = it.next()?.trim();
            let name = it.next()?.trim();
            if id.is_empty() {
                return None;
            }
            let is_default = it.next().is_some_and(|d| d.trim() == "1");
            Some(MicDevice {
                id: id.to_string(),
                name: if name.is_empty() {
                    id.to_string()
                } else {
                    name.to_string()
                },
                is_default,
            })
        })
        .collect()
}

/// `unim-voice --list-mics` 를 돌려 마이크 목록을 얻는다(최대 약 3초). 못 얻으면 빈 목록. UI 스레드에서 부르지 말 것.
#[must_use]
pub fn list_mics() -> Vec<MicDevice> {
    let Ok(mut child) = voice_command()
        .arg("--list-mics")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return Vec::new();
    };
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() < TIMEOUT => std::thread::sleep(Duration::from_millis(30)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Vec::new();
            }
        }
    };
    let mut out = String::new();
    if let Some(mut so) = child.stdout.take() {
        if !status.success() || so.read_to_string(&mut out).is_err() {
            return Vec::new();
        }
    }
    parse_mic_lines(&out)
}

/// 백그라운드 스레드에서 [`list_mics`] 를 돌리고 `done` 을 **그 스레드에서** 부른다.
pub fn list_mics_async(done: impl FnOnce(Vec<MicDevice>) + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("unim-voice-list-mics".into())
        .spawn(move || done(list_mics()));
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gpu_lines_and_ignores_noise() {
        let out = "gpu\tvulkan\tNVIDIA GeForce RTX 5060 Ti\nwarning: x\ngpu\tvulkan\tAMD Radeon Graphics\ngpu\tvulkan\t\ngpu\n";
        let v = parse_gpu_lines(out);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0], GpuInfo { kind: "vulkan".into(), name: "NVIDIA GeForce RTX 5060 Ti".into() });
        assert_eq!(v[1].name, "AMD Radeon Graphics");
        assert_eq!(parse_gpu_lines(""), [] as [crate::voice_devices::GpuInfo; 0]);
    }

    #[test]
    fn parses_auto_line() {
        assert_eq!(parse_auto_line("gpu\tvulkan\tX\nauto\tgpu\n"), Some(true));
        assert_eq!(parse_auto_line("auto\tcpu\n"), Some(false));
        // 옛 unim-voice — auto 줄 없음 / 이상한 값
        assert_eq!(parse_auto_line("gpu\tvulkan\tX\n"), None);
        assert_eq!(parse_auto_line("auto\tmaybe\n"), None);
        // gpu 줄 해석은 auto 줄과 섞이지 않는다
        assert_eq!(parse_gpu_lines("auto\tgpu\n").len(), 0);
        let old = DeviceProbe { gpu: GpuProbe::Found(vec![GpuInfo { kind: "vulkan".into(), name: "X".into() }]), auto_gpu: None, engines: None };
        assert!(old.auto_uses_gpu());
        let integrated_only = DeviceProbe { auto_gpu: Some(false), ..old.clone() };
        assert!(!integrated_only.auto_uses_gpu());
        assert!(!DeviceProbe { gpu: GpuProbe::None, auto_gpu: None, engines: None }.auto_uses_gpu());
    }

    #[test]
    #[allow(non_snake_case)]
    fn engine_lines() {
        let (TranscribeCpp, SherpaOnnx) = (
            unim::config::VoiceEngine::TranscribeCpp,
            unim::config::VoiceEngine::SherpaOnnx,
        );
        assert_eq!(parse_engine_lines("gpu\tvulkan\tX\nauto\tgpu\n"), [TranscribeCpp], "옛 unim-voice");
        assert_eq!(
            parse_engine_lines("auto\tcpu\nengine\ttranscribe-cpp\nengine\tsherpa-onnx\nengine\tnope\n"),
            [TranscribeCpp, SherpaOnnx]
        );
        assert!(
            parse_engine_lines("auto\tcpu\nengine\tnope\n").is_empty(),
            "모르는 엔진만 든 새 unim-voice 를 transcribe-cpp 로 보지 않는다"
        );
        assert!(
            parse_engine_lines("auto\tcpu\nengine\tnone\n").is_empty(),
            "엔진 없는 빌드"
        );
        let p = DeviceProbe { gpu: GpuProbe::None, auto_gpu: None, engines: Some(vec![TranscribeCpp]) };
        assert!(p.has_engine(TranscribeCpp) && !p.has_engine(SherpaOnnx));
        assert!(DeviceProbe { engines: None, ..p }.has_engine(SherpaOnnx), "조사 실패는 막지 않는다");
    }

    #[test]
    fn probe_semantics() {
        let found = GpuProbe::Found(vec![GpuInfo { kind: "vulkan".into(), name: "X".into() }]);
        assert!(!found.blocks_setting());
        assert_eq!(found.first_name(), Some("X"));
        assert!(GpuProbe::None.blocks_setting());
        assert!(!GpuProbe::Unknown.blocks_setting());
        assert_eq!(GpuProbe::Unknown.first_name(), None);
    }
}
