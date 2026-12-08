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
    pub fn blocks_setting(&self) -> bool {
        matches!(self, Self::None)
    }
    /// 대표(첫 번째) GPU 이름.
    pub fn first_name(&self) -> Option<&str> {
        match self {
            Self::Found(v) => v.first().map(|g| g.name.as_str()),
            _ => None,
        }
    }
}

/// `--list-devices` 출력을 해석한다. `gpu\t종류\t이름` 이 아닌 줄은 무시한다.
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

/// 장치 조사 결과 전체 — GPU 목록과 "자동일 때 쓸 장치".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceProbe {
    pub gpu: GpuProbe,
    /// 연산 장치가 자동일 때 GPU 를 쓰는가(별도 그래픽카드가 있을 때만 참). `unim-voice` 가 `auto` 줄을 안
    /// 내는 옛 버전이거나 조사 실패면 `None` — 그때는 GPU 줄이 있으면 GPU 로 본다([`DeviceProbe::auto_uses_gpu`]).
    pub auto_gpu: Option<bool>,
}

impl DeviceProbe {
    /// 자동일 때 GPU 를 쓰는가 — `auto` 줄이 없으면 GPU 가 있는지로 대신한다.
    pub fn auto_uses_gpu(&self) -> bool {
        self.auto_gpu.unwrap_or(matches!(self.gpu, GpuProbe::Found(_)))
    }
}

/// 막는 조사(최대 약 3초). UI 스레드에서 부르지 말 것.
pub fn probe() -> GpuProbe {
    probe_full().gpu
}

/// [`probe`] 와 같되 `auto` 줄도 돌려준다. 막는 조사 — UI 스레드에서 부르지 말 것.
pub fn probe_full() -> DeviceProbe {
    let unknown = DeviceProbe { gpu: GpuProbe::Unknown, auto_gpu: None };
    let Ok(mut child) = Command::new("unim-voice")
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
    DeviceProbe { gpu, auto_gpu: parse_auto_line(&out) }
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
        assert!(parse_gpu_lines("").is_empty());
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
        let old = DeviceProbe { gpu: GpuProbe::Found(vec![GpuInfo { kind: "vulkan".into(), name: "X".into() }]), auto_gpu: None };
        assert!(old.auto_uses_gpu());
        let integrated_only = DeviceProbe { auto_gpu: Some(false), ..old.clone() };
        assert!(!integrated_only.auto_uses_gpu());
        assert!(!DeviceProbe { gpu: GpuProbe::None, auto_gpu: None }.auto_uses_gpu());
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
