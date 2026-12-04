//! 음성 입력 카드가 쓰는 기기 조사(GPU·마이크).
//!
//! Linux 는 `unim-gui-common` 의 조사기를 그대로 쓴다. 다른 OS 에는 그 크레이트가
//! 없으므로(`Cargo.toml` 의 linux 전용 의존) 같은 이름의 자리표시를 둔다 — 조사를
//! 하지 않으니 GPU 는 "확인 못 함"(설정을 막지 않음), 마이크는 시스템 기본 + 저장값뿐이다.

#[cfg(target_os = "linux")]
pub use unim_gui_common::audio_devices::{mic_choices, AudioSource};
#[cfg(target_os = "linux")]
pub use unim_gui_common::voice_devices::GpuProbe;

#[cfg(not(target_os = "linux"))]
#[allow(dead_code)] // 조사하지 않으므로 장치 값이 만들어지지 않는다
mod fallback {
    /// 마이크 한 대 (조사하지 않으므로 만들어지지 않는다).
    #[derive(Debug, Clone)]
    pub struct AudioSource {
        pub name: String,
        pub description: String,
    }

    /// GPU 조사 결과 — 이 OS 에서는 조사하지 않는다.
    #[derive(Debug, Clone)]
    pub enum GpuProbe {}

    impl GpuProbe {
        pub fn blocks_setting(&self) -> bool {
            match *self {}
        }
        pub fn first_name(&self) -> Option<&str> {
            match *self {}
        }
    }

    pub struct MicChoices {
        pub labels: Vec<String>,
        pub names: Vec<String>,
        pub selected: usize,
    }

    /// Linux 판과 같은 규칙: 0 번 = 시스템 기본, 목록에 없는 저장값은 끝에 덧붙여 잃지 않는다.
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
}

#[cfg(not(target_os = "linux"))]
pub use fallback::{mic_choices, AudioSource, GpuProbe};
