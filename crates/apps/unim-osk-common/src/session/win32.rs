//! Windows: 뮤텍스로 단일 인스턴스를 지키고, 명령은 창 메시지로 받는다. 한/영 상태는 공유 메모리에서 읽는다.

use std::sync::OnceLock;
use std::time::Duration;

use unim::config::InputCategory;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, WPARAM};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_DWORD, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::Win32::System::Threading::{CreateMutexW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_NUMLOCK};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, MSG, PM_NOREMOVE, PeekMessageW, PostMessageW, RegisterWindowMessageW, SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SystemParametersInfoW,
};
use windows::core::{HSTRING, w};

use super::{Command, Event, post};
use crate::core::real_keys::Stroke;
use crate::window::class_name;

/// 다른 인스턴스에 명령을 보내는 창 메시지 번호.
pub fn command_message() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    // SAFETY: 상수 문자열을 넘기는 등록 호출.
    *ID.get_or_init(|| unsafe { RegisterWindowMessageW(w!("UnimScreenKeyboardCommand")) })
}

/// 창 메시지로 온 명령. 모르는 값은 버린다.
pub fn remote_command(code: usize) {
    let command = match code {
        1 => Command::Show,
        2 => Command::Hide,
        3 => Command::Toggle,
        _ => return,
    };
    post(Event::Command(command));
}

#[must_use]
pub fn send_to_running(c: Command) -> bool {
    let code = match c {
        Command::Show => 1,
        Command::Hide => 2,
        Command::Toggle => 3,
    };
    // SAFETY: 찾은 창에 값만 담은 메시지를 보낸다.
    unsafe {
        let Ok(hwnd) = FindWindowW(&HSTRING::from(class_name()), None) else {
            return false;
        };
        PostMessageW(Some(hwnd), command_message(), WPARAM(code), LPARAM(0)).is_ok()
    }
}

/// 입력기(TSF)가 실제로 누른 글쇠를 알리는 창 메시지. 값은 evdev 번호이고, 뗀 것이면 [`unim_windows_common::key_echo::UP`] 이 붙는다.
pub fn real_key_message() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    *ID.get_or_init(unim_windows_common::key_echo::message)
}

pub fn real_key(value: usize) {
    let up = value & unim_windows_common::key_echo::UP != 0;
    if let Ok(code) = u16::try_from(value & !unim_windows_common::key_echo::UP) {
        post(Event::RealKey(code, if up { Stroke::Up } else { Stroke::Down }));
    }
}

/// 입력기는 창이 보일 때만 알리므로 따로 부탁할 것이 없다.
pub fn watch_keys(_on: bool) {}

/// 이미 떠 있는가. 창은 숨어 있는 동안 없으므로 뮤텍스로 본다.
#[must_use]
pub fn is_running() -> bool {
    // SAFETY: 이름만 넘기는 호출. 연 것은 바로 닫는다.
    unsafe {
        OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, instance_name()).is_ok_and(|h| {
            let _ = CloseHandle(h);
            true
        })
    }
}

fn instance_name() -> windows::core::PCWSTR {
    if crate::is_pad() { w!("Local\\unim-osk-pad") } else { w!("Local\\unim-osk") }
}

/// 켜짐·꺼짐만 읽는다.
#[allow(clippy::unnecessary_wraps, reason = "Linux 쪽과 모양을 맞춘다")]
#[must_use]
pub fn num_lock_reader() -> Option<Box<dyn FnMut() -> Option<bool>>> {
    Some(Box::new(|| {
        let mut msg = MSG::default();
        // SAFETY: 이 스레드의 메시지 줄을 비켜 보고(그래야 글쇠 상태가 새로 읽힌다) 상태를 묻는다.
        unsafe {
            let _ = PeekMessageW(&raw mut msg, None, 0, 0, PM_NOREMOVE);
            Some(GetKeyState(i32::from(VK_NUMLOCK.0)) & 1 != 0)
        }
    }))
}

/// Windows 에는 창을 대신 띄우는 쪽이 없다.
pub fn report_visible(_visible: bool) {}

/// 프로세스가 끝날 때까지 쥐고 있는다(닫지 않아도 운영체제가 푼다).
pub struct Instance(#[allow(dead_code, reason = "쥐고 있기만 한다")] HANDLE);

/// 단일 인스턴스 이름을 얻고 명령을 받기 시작한다.
///
/// # Errors
/// 이름을 얻지 못했을 때. `true` 는 이미 다른 인스턴스가 있다는 뜻이다.
pub fn start() -> Result<Instance, bool> {
    // SAFETY: 이름만 넘기는 호출. 바로 뒤에 마지막 오류를 읽는다.
    unsafe {
        let h = CreateMutexW(None, true, instance_name()).map_err(|_| false)?;
        if GetLastError() == ERROR_ALREADY_EXISTS { Err(true) } else { Ok(Instance(h)) }
    }
}

/// 한/영 상태는 TSF 가 공유 메모리에 게시한다. 알림이 없어 조금씩 들여다본다.
pub fn watch() {
    std::thread::spawn(|| {
        let mut last = None;
        let mut config = None;
        loop {
            if let Ok(s) = unim_windows_common::mode_share::read()
                && let Some(category) = s.category
                && last != Some(category)
            {
                last = Some(category);
                post(Event::Mode(category == InputCategory::Korean));
            }
            // 설정 앱이 자판을 바꾸면 파일 시각이 바뀐다.
            let stamp = super::config_stamp();
            if config != Some(stamp) {
                if config.is_some() {
                    post(Event::ConfigChanged);
                }
                config = Some(stamp);
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    });
}

/// 숫자패드용 키패드 자판을 바꾼다. TSF 는 설정 파일의 시각을 보고 다시 읽는다.
#[must_use]
pub fn set_keypad_layout(name: &str) -> bool {
    unim::quick_menu::save_choice(unim::quick_menu::QuickKind::Keypad, name).is_ok()
}

/// 접근성 관련 시스템 설정: (고대비, 글자 배율).
#[must_use]
pub fn system_look() -> (bool, f32) {
    let mut hc = HIGHCONTRASTW { cbSize: unim_num::size_u32::<HIGHCONTRASTW>(), ..Default::default() };
    // SAFETY: 크기를 채운 구조체를 넘긴다.
    let contrast = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            Some((&raw mut hc).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok()
        && hc.dwFlags.contains(HCF_HIGHCONTRASTON);
    let (mut value, mut len) = (0_u32, unim_num::size_u32::<u32>());
    // SAFETY: 크기를 맞춘 DWORD 버퍼.
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Accessibility"),
            w!("TextScaleFactor"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&raw mut len),
        )
    }
    .is_ok();
    (contrast, if ok { unim_num::u32_to_f32(value) / 100.0 } else { 1.0 })
}

/// 로그인할 때 저절로 띄우기를 켜거나 끈다.
///
/// # Errors
/// 자동 시작 등록을 고치지 못했을 때.
pub fn set_autostart(on: bool, _background: bool) -> std::io::Result<()> {
    const RUN: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    const VALUE: windows::core::PCWSTR = w!("UnimScreenKeyboard");
    // SAFETY: 널로 끝나는 문자열과 그 길이를 넘긴다.
    let result = unsafe {
        if on {
            let exe = std::env::current_exe()?;
            let command: Vec<u16> =
                format!("\"{}\" --show", exe.display()).encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = u32::try_from(command.len() * 2).unwrap_or(0);
            RegSetKeyValueW(HKEY_CURRENT_USER, RUN, VALUE, REG_SZ.0, Some(command.as_ptr().cast()), bytes)
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, VALUE);
            return Ok(());
        }
    };
    result.ok().map_err(std::io::Error::other)
}

/// UNIM 설정 앱을 띄운다(같은 설치 폴더).
pub fn open_unim_settings() {
    let program = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("unim-settings.exe")))
        .unwrap_or_else(|| "unim-settings.exe".into());
    let _ = std::process::Command::new(program).spawn();
}

pub fn play_click(wav: Vec<u8>) {
    // 비동기 재생이라 소리가 끝날 때까지 자료가 살아 있어야 한다.
    static CLICK: OnceLock<Vec<u8>> = OnceLock::new();
    let data = CLICK.get_or_init(|| wav);
    // SAFETY: 프로세스가 끝날 때까지 살아 있는 WAV 자료를 가리킨다.
    unsafe {
        let _ = PlaySoundW(windows::core::PCWSTR(data.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}
