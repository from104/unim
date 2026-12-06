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

/// 막는 조사(최대 약 3초). UI 스레드에서 부르지 말 것.
pub fn probe() -> GpuProbe {
    let Ok(mut child) = Command::new("unim-voice")
        .arg("--list-devices")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return GpuProbe::Unknown;
    };
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() < TIMEOUT => std::thread::sleep(Duration::from_millis(30)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return GpuProbe::Unknown;
            }
        }
    };
    if !status.success() {
        return GpuProbe::Unknown;
    }
    let mut out = String::new();
    if let Some(mut so) = child.stdout.take() {
        if so.read_to_string(&mut out).is_err() {
            return GpuProbe::Unknown;
        }
    }
    let gpus = parse_gpu_lines(&out);
    if gpus.is_empty() {
        GpuProbe::None
    } else {
        GpuProbe::Found(gpus)
    }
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
    fn probe_semantics() {
        let found = GpuProbe::Found(vec![GpuInfo { kind: "vulkan".into(), name: "X".into() }]);
        assert!(!found.blocks_setting());
        assert_eq!(found.first_name(), Some("X"));
        assert!(GpuProbe::None.blocks_setting());
        assert!(!GpuProbe::Unknown.blocks_setting());
        assert_eq!(GpuProbe::Unknown.first_name(), None);
    }
}
