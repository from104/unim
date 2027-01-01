//! 게임패드 단추를 스위치로 쓴다. 첫 단추가 첫째 스위치, 나머지 단추가 둘째 스위치다.
//! 특수교육에서 쓰는 스위치 상자 가운데 게임패드로 잡히는 것이 많다.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// 버리면 읽기를 멈춘다.
pub struct Gamepad(Arc<AtomicBool>);

impl Gamepad {
    pub fn start(on_press: impl Fn(u8) + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        // 멈춘 뒤 늦게 끝나는 스레드가 새로 켠 것과 함께 두 번 누르지 않게 한다.
        std::thread::spawn(move || {
            run(&stopped, &|which| {
                if !stopped.load(Ordering::Relaxed) {
                    on_press(which);
                }
            });
        });
        Self(stop)
    }
}

impl Drop for Gamepad {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// 꽂힌 게임패드가 없을 때 다시 찾아보는 간격.
const RETRY: Duration = Duration::from_secs(2);

#[cfg(target_os = "linux")]
fn run(stop: &AtomicBool, on_press: &dyn Fn(u8)) {
    use std::fs::File;
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    const BUTTON: u8 = 1;
    let mut pads: Vec<File> = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        if pads.is_empty() {
            pads = (0..8)
                .filter_map(|i| {
                    std::fs::OpenOptions::new()
                        .read(true)
                        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
                        .open(format!("/dev/input/js{i}"))
                        .ok()
                })
                .collect();
            if pads.is_empty() {
                std::thread::sleep(RETRY);
                continue;
            }
        }
        let mut fds: Vec<libc::pollfd> =
            pads.iter().map(|p| libc::pollfd { fd: p.as_raw_fd(), events: libc::POLLIN, revents: 0 }).collect();
        // SAFETY: 길이를 맞춘 배열. 0.3초마다 깨어나 멈춤을 본다.
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 300) };
        let mut lost = false;
        for (pad, fd) in pads.iter_mut().zip(&fds) {
            if fd.revents == 0 {
                continue;
            }
            // struct js_event { u32 time; s16 value; u8 type; u8 number }. 처음 상태 알림(0x80)은 버린다.
            let mut e = [0_u8; 8];
            loop {
                match pad.read(&mut e) {
                    Ok(8) => {
                        if e[6] == BUTTON && e[4] == 1 {
                            on_press(u8::from(e[7] != 0));
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
                    _ => {
                        lost = true;
                        break;
                    }
                }
            }
        }
        // 뽑혔으면 처음부터 다시 찾는다.
        if lost {
            pads.clear();
        }
    }
}

#[cfg(windows)]
fn run(stop: &AtomicBool, on_press: &dyn Fn(u8)) {
    use windows::Win32::UI::Input::XboxController::{XINPUT_GAMEPAD_A, XINPUT_STATE, XInputGetState};

    let mut last = [0_u16; 4];
    let mut connected = [true; 4];
    let mut since_scan = Duration::ZERO;
    while !stop.load(Ordering::Relaxed) {
        // 꽂히지 않은 자리를 자주 물으면 느리다 — 2초에 한 번만 다시 묻는다.
        if since_scan >= RETRY {
            connected = [true; 4];
            since_scan = Duration::ZERO;
        }
        for i in 0..4 {
            if !connected[i] {
                continue;
            }
            let mut state = XINPUT_STATE::default();
            // SAFETY: 값만 채우는 조회.
            if unsafe { XInputGetState(u32::try_from(i).unwrap_or(0), &raw mut state) } != 0 {
                connected[i] = false;
                last[i] = 0;
                continue;
            }
            let now = state.Gamepad.wButtons.0;
            let pressed = now & !last[i];
            last[i] = now;
            if pressed != 0 {
                on_press(u8::from(pressed & XINPUT_GAMEPAD_A.0 == 0));
            }
        }
        let wait = if connected.contains(&true) { Duration::from_millis(15) } else { Duration::from_millis(300) };
        std::thread::sleep(wait);
        since_scan += wait;
    }
}
