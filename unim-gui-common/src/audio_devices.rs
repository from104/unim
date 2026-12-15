//! 마이크(오디오 입력 장치) 목록·음량 — `pactl` 기반 공용 헬퍼.
//!
//! 설정 앱(GTK·Slint)과 popup-service 의 음성 막대 톱니 창이 같은 목록을 쓴다. PipeWire·PulseAudio
//! 모두 `pactl` 이 받는다. 모든 호출은 **자식 프로세스 + 제한 시간**이라 UI 스레드에서 부르지 말고
//! [`run_async`] 로 돌린 뒤 결과를 자기 툴킷 메인 스레드로 넘긴다. `pactl` 이 없거나 실패하면 빈 목록·`None`
//! 이다(막지 않음). 모니터 소스(`.monitor`, 스피커 소리를 되받는 가상 입력)는 목록에서 뺀다.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// 호출 하나의 제한 시간.
const TIMEOUT: Duration = Duration::from_secs(2);

/// 입력 장치 한 대.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioSource {
    /// 장치 이름 (`pw-record --target`·`parecord -d` 에 넘기는 값)
    pub name: String,
    /// 사람이 읽는 이름
    pub description: String,
}

/// 제한 시간 안에 `pactl` 을 돌려 표준출력을 돌려준다. 실패·시간 초과는 `None`.
fn pactl(args: &[&str]) -> Option<String> {
    let mut child = Command::new("pactl")
        .args(args)
        .env("LC_ALL", "C") // 출력 키(Name:·Description:)를 번역하지 않게
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    // 출력이 파이프 버퍼보다 클 수 있어(장치 속성) 기다리는 동안 별도 스레드가 읽는다.
    let mut so = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = so.read_to_string(&mut s);
        s
    });
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                let out = reader.join().ok()?;
                return st.success().then_some(out);
            }
            Ok(None) if start.elapsed() < TIMEOUT => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// `pactl list sources` 출력에서 마이크 목록을 뽑는다(모니터 소스 제외).
pub fn parse_sources(out: &str) -> Vec<AudioSource> {
    let mut v = Vec::new();
    let mut name: Option<String> = None;
    let mut desc = String::new();
    let mut monitor = false;
    let mut flush = |name: &mut Option<String>, desc: &mut String, monitor: &mut bool| {
        if let Some(n) = name.take() {
            if !*monitor && !n.ends_with(".monitor") {
                let d = if desc.is_empty() { n.clone() } else { desc.clone() };
                v.push(AudioSource { name: n, description: d });
            }
        }
        desc.clear();
        *monitor = false;
    };
    for line in out.lines() {
        if line.starts_with("Source #") {
            flush(&mut name, &mut desc, &mut monitor);
            continue;
        }
        let t = line.trim();
        if let Some(r) = t.strip_prefix("Name:") {
            name = Some(r.trim().to_string());
        } else if let Some(r) = t.strip_prefix("Description:") {
            desc = r.trim().to_string();
        } else if let Some(r) = t.strip_prefix("Monitor of Sink:") {
            monitor = r.trim() != "n/a";
        }
    }
    flush(&mut name, &mut desc, &mut monitor);
    v
}

/// 입력 장치 목록(막는 호출, 최대 약 2초).
pub fn list_sources() -> Vec<AudioSource> {
    pactl(&["list", "sources"]).map(|o| parse_sources(&o)).unwrap_or_default()
}

/// 시스템 기본 입력 장치 이름.
pub fn default_source() -> Option<String> {
    pactl(&["get-default-source"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// `pactl get-source-volume` 출력에서 첫 채널의 퍼센트를 뽑는다. 예: `Volume: mono: 65536 / 100% / 0.00 dB`
pub fn parse_volume_percent(out: &str) -> Option<u32> {
    let i = out.find('%')?;
    let head = &out[..i];
    let digits: String = head
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    digits.parse().ok()
}

/// pactl 에 넘길 장치 이름. 빈 값은 시스템 기본. `-` 로 시작하는 이름은 pactl 이 옵션으로
/// 읽으므로 거절한다(설정 파일·D-Bus 로 들어온 값이라 믿지 않는다. 실제 장치 이름은 `-` 로
/// 시작하지 않는다).
fn source_arg(name: &str) -> Option<&str> {
    if name.is_empty() {
        Some("@DEFAULT_SOURCE@")
    } else if name.starts_with('-') {
        None
    } else {
        Some(name)
    }
}

/// `name`(빈 문자열 = 시스템 기본) 입력 장치의 음량 퍼센트(0~150 정도).
pub fn get_volume(name: &str) -> Option<u32> {
    let target = source_arg(name)?;
    pactl(&["get-source-volume", target]).and_then(|o| parse_volume_percent(&o))
}

/// 입력 장치 음량을 `percent`(0~100, 넘으면 100으로 자름)로 바꾼다 — **시스템 장치 음량 자체**다.
pub fn set_volume(name: &str, percent: u32) -> bool {
    let Some(target) = source_arg(name) else {
        return false;
    };
    let v = format!("{}%", percent.min(100));
    pactl(&["set-source-volume", target, &v]).is_some()
}

/// 마이크 선택 목록 한 벌 — 설정 화면용.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicChoices {
    /// 화면에 보일 이름 (0 번 = 시스템 기본)
    pub labels: Vec<String>,
    /// 설정에 저장할 장치 이름 (0 번 = 빈 문자열)
    pub names: Vec<String>,
    /// 저장된 값에 해당하는 항목 번호
    pub selected: usize,
}

/// 장치 목록과 저장된 마이크로 선택 목록을 만든다. 저장된 마이크가 지금 목록에 없으면
/// `missing_label` 로 끝에 덧붙여 값을 잃지 않게 한다(저장값은 건드리지 않는다).
pub fn mic_choices(
    devices: &[AudioSource],
    saved: &str,
    default_label: &str,
    missing_label: &str,
) -> MicChoices {
    let mut labels = vec![default_label.to_string()];
    let mut names = vec![String::new()];
    for d in devices {
        labels.push(d.description.clone());
        names.push(d.name.clone());
    }
    let selected = match names.iter().position(|n| n == saved) {
        Some(i) => i,
        None => {
            labels.push(missing_label.to_string());
            names.push(saved.to_string());
            names.len() - 1
        }
    };
    MicChoices { labels, names, selected }
}

/// 백그라운드 스레드에서 `work` 를 돌리고 결과를 `done` 에 **그 스레드에서** 넘긴다.
pub fn run_async<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(T) + Send + 'static,
) {
    let _ = std::thread::Builder::new()
        .name("unim-audio-devices".into())
        .spawn(move || done(work()));
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "Source #1\n\tState: RUNNING\n\tName: alsa_output.pci.analog-stereo.monitor\n\tDescription: Monitor of Speaker\n\tMonitor of Sink: alsa_output.pci.analog-stereo\n\nSource #2\n\tName: alsa_input.usb-Mic.mono\n\tDescription: USB Mic\n\tMute: no\n\tVolume: mono: 65536 / 100% / 0.00 dB\n\tMonitor of Sink: n/a\n\nSource #3\n\tName: alsa_input.pci.analog-stereo\n\tMonitor of Sink: n/a\n";

    #[test]
    fn parses_sources_and_skips_monitors() {
        let v = parse_sources(SAMPLE);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0], AudioSource { name: "alsa_input.usb-Mic.mono".into(), description: "USB Mic".into() });
        // 설명이 없으면 이름으로 대신한다.
        assert_eq!(v[1].description, "alsa_input.pci.analog-stereo");
        assert!(parse_sources("").is_empty());
    }

    #[test]
    fn mic_choices_keep_saved_value() {
        let devs = parse_sources(SAMPLE);
        let c = mic_choices(&devs, "", "기본", "없음");
        assert_eq!((c.labels.len(), c.selected), (3, 0));
        let c = mic_choices(&devs, "alsa_input.usb-Mic.mono", "기본", "없음");
        assert_eq!((c.selected, c.names[c.selected].as_str()), (1, "alsa_input.usb-Mic.mono"));
        // 저장된 마이크가 목록에 없으면 끝에 덧붙인다 — 값을 잃지 않는다.
        let c = mic_choices(&devs, "gone", "기본", "없음 (gone)");
        assert_eq!(c.selected, 3);
        assert_eq!(c.names[3], "gone");
        assert_eq!(c.labels[3], "없음 (gone)");
    }

    #[test]
    fn parses_volume_percent() {
        assert_eq!(parse_volume_percent("Volume: mono: 65536 / 100% / 0.00 dB\n"), Some(100));
        assert_eq!(parse_volume_percent("Volume: front-left: 40000 /  61% / -13 dB,   front-right: 40000 /  61%"), Some(61));
        assert_eq!(parse_volume_percent("no volume"), None);
    }
}
