// Windows: 콘솔 창 없이 GUI 로만 뜬다(설정 앱과 같다).
#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod change_text;
mod helpers;
mod keyboard;
mod logic;
mod state;
mod try_typing;

rust_i18n::i18n!("locales", fallback = "en");

slint::include_modules!();

/// 창의 `app_id` — 설치되는 `.desktop` 파일명(확장자 제외)과 같아야 작업표시줄 아이콘이 맞는다.
#[cfg(target_os = "linux")]
const APP_ID: &str = "io.github.from104.unim.KeymapStudio";

/// winit 백엔드를 직접 만들어 창의 `app_id` 를 지정한다(Slint 에는 대응 API 가 없다).
/// 실패해도 기본 백엔드로 진행한다 — 아이콘만 기본값이 된다.
#[cfg(target_os = "linux")]
fn install_backend_with_app_id() {
    use i_slint_backend_winit::winit::platform::wayland::WindowAttributesExtWayland;

    let backend = match i_slint_backend_winit::Backend::builder()
        .with_renderer_name("skia")
        .with_window_attributes_hook(|attrs| attrs.with_name(APP_ID, ""))
        .build()
    {
        Ok(b) => b,
        Err(e) => {
            eprintln!("[unim-keymap-studio] winit 백엔드 생성 실패 — 기본 백엔드로 진행한다: {e}");
            return;
        }
    };
    if let Err(e) = slint::platform::set_platform(Box::new(backend)) {
        eprintln!("[unim-keymap-studio] 백엔드 등록 실패 — 기본 백엔드로 진행한다: {e}");
    }
}

/// Windows: 조합 없이 확정된 글(한글 상태의 기호·공백, 영문 상태의 글자)을 winit 이 버리지 않게
/// 메시지 훅을 단 winit 백엔드를 쓴다(`unim_windows_common::ime_queue`). 실패하면 기본 백엔드로 진행한다.
#[cfg(windows)]
fn install_backend_with_ime_hook() {
    use i_slint_backend_winit::winit::{event_loop::EventLoop, platform::windows::EventLoopBuilderExtWindows};

    let mut events = EventLoop::with_user_event();
    events.with_msg_hook(unim_windows_common::ime_queue::unpaired_commit_hook());
    let installed = i_slint_backend_winit::Backend::builder()
        .with_renderer_name("skia")
        .with_event_loop_builder(events)
        .build()
        .and_then(|b| {
            slint::platform::set_platform(Box::new(b)).map_err(|e| slint::PlatformError::Other(e.to_string()))
        });
    if let Err(e) = installed {
        eprintln!("[unim-keymap-studio] winit 백엔드 준비 실패 — 기본 백엔드로 진행한다: {e}");
    }
}

/// fontconfig 로 실제 설치된 한글 글꼴 이름을 얻는다.
#[cfg(target_os = "linux")]
fn linux_korean_font_family() -> Option<String> {
    fc_match_family(":lang=ko")
}

/// fontconfig 패턴에 맞는 첫 글꼴 이름.
#[cfg(target_os = "linux")]
fn fc_match_family(pattern: &str) -> Option<String> {
    let out = std::process::Command::new("fc-match")
        .args(["-f", "%{family}", pattern])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let first = stdout.split(',').next().unwrap_or("").trim();
    (!first.is_empty()).then(|| first.to_string())
}

const USAGE: &str = "Usage: unim-keymap-studio [OPTION]

View and edit UNIM keyboard layout profiles.

Options:
      --edit NAME  Open the layout NAME (a built-in one is offered as a copy)
  -h, --help       Print usage and exit
  -V, --version    Print version and exit
";

/// 명령줄 옵션. 창을 띄우기 전에 처리한다. `Ok` 는 창에서 열 자판, `Err` 는 바로 끝낼 종료 코드.
fn handle_args(mut args: impl Iterator<Item = String>) -> Result<Option<String>, std::process::ExitCode> {
    let Some(arg) = args.next() else { return Ok(None) };
    let code = match arg.as_str() {
        "--edit" => {
            if let Some(name) = args.next() {
                return Ok(Some(name));
            }
            eprintln!("unim-keymap-studio: --edit needs a layout name\n\n{USAGE}");
            std::process::ExitCode::from(2)
        }
        "-h" | "--help" => {
            print!("{USAGE}");
            std::process::ExitCode::SUCCESS
        }
        "-V" | "--version" => {
            println!("unim-keymap-studio {}", env!("CARGO_PKG_VERSION"));
            std::process::ExitCode::SUCCESS
        }
        other => {
            eprintln!("unim-keymap-studio: unknown option '{other}'\n\n{USAGE}");
            std::process::ExitCode::from(2)
        }
    };
    Err(code)
}

fn main() -> Result<std::process::ExitCode, Box<dyn std::error::Error>> {
    let edit = match handle_args(std::env::args().skip(1)) {
        Ok(edit) => edit,
        Err(code) => return Ok(code),
    };
    unim_keymap_common::init_locale();
    let locale = unim_keymap_common::detect_locale();
    rust_i18n::set_locale(locale);

    // 백엔드는 winit + skia(작은 한글 획 힌팅). 사용자가 SLINT_BACKEND 를 지정했으면 따른다.
    if std::env::var("SLINT_BACKEND").is_err() {
        // SAFETY: 스레드를 만들기 전, 진입부의 단일 스레드에서만 부른다.
        unsafe { std::env::set_var("SLINT_BACKEND", "winit-skia") };
        #[cfg(target_os = "linux")]
        install_backend_with_app_id();
        #[cfg(windows)]
        install_backend_with_ime_hook();
    }

    let ui = StudioWindow::new()?;
    ui.set_app_version(env!("CARGO_PKG_VERSION").into());

    #[cfg(target_os = "linux")]
    ui.set_ui_font_family(
        linux_korean_font_family()
            .unwrap_or_else(|| "Noto Sans CJK KR".to_string())
            .into(),
    );
    #[cfg(target_os = "linux")]
    if let Some(mono) = fc_match_family("monospace") {
        ui.set_mono_font_family(mono.into());
    }
    // Windows: 라틴 문자는 Segoe UI, 한글은 시스템 대체 글꼴(맑은 고딕)로 그린다. 맑은 고딕을
    // 기본 글꼴로 두면 역슬래시(U+005C)가 ₩ 로 그려져 자판의 역슬래시 키와 규칙 표시가
    // 틀려 보인다. 고정폭은 Consolas.
    #[cfg(windows)]
    {
        ui.set_ui_font_family("Segoe UI".into());
        ui.set_mono_font_family("Consolas".into());
    }

    // 개발용: 디버그 빌드에서만 UNIM_STUDIO_SCHEME=dark|light 로 다크·라이트를 고정한다(스크린샷 비교용).
    #[cfg(debug_assertions)]
    if let Ok(v) = std::env::var("UNIM_STUDIO_SCHEME") {
        ui.global::<Theme>().set_dark(v == "dark");
    }

    // 첫 컴포넌트 생성 뒤에 골라야 한다. 빈 문자열은 원문(한국어).
    let _ = slint::select_bundled_translation(if locale == "ko" { "" } else { "en" });

    let _app = app::install(&ui, edit.as_deref());
    ui.run()?;
    Ok(std::process::ExitCode::SUCCESS)
}
