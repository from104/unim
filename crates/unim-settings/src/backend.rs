//! Slint 백엔드·글꼴 준비


/// fontconfig(`fc-match`)로 한국어 지원 폰트의 실제 패밀리명을 질의한다.
///
/// `%{family}` 는 콤마로 여러 값을 반환할 수 있어 첫 패밀리만 취한다. fc-match 미설치·
/// 실패·빈 결과는 `None` → 호출부가 Noto 로 폴백한다. 시작 시 1회 동기 호출.
#[cfg(target_os = "linux")]
pub(super) fn linux_korean_font_family() -> Option<String> {
    let out = std::process::Command::new("fc-match")
        .args(["-f", "%{family}", ":lang=ko"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let first = stdout.split(',').next().unwrap_or("").trim();
    if first.is_empty() {
        None
    } else {
        Some(first.to_string())
    }
}

/// 창의 `app_id` — **설치되는 `.desktop` 파일명(확장자 제외)과 반드시 같아야 한다.**
///
/// 데스크톱 셸은 창의 `app_id` 로 `applications/<app_id>.desktop` 을 찾아 그 파일의
/// `Icon=` 으로 작업표시줄·오버뷰 아이콘을 정한다. 한 글자만 어긋나도 매칭이 실패해
/// 조용히 기본 아이콘이 뜬다(설치 파일: `unim-settings/data/…SettingsSlint.desktop`,
/// Makefile `install-settings`, `packaging/debian/unim-settings.install`).
#[cfg(target_os = "linux")]
const APP_ID: &str = "io.github.from104.unim.SettingsSlint";

/// winit 백엔드를 직접 만들어 창의 `app_id` 를 지정한다.
///
/// GTK 앱(`unim-indicator`·`unim-keymap-studio`)은 `application_id()` 한 줄로 끝나지만
/// Slint 에는 대응 API 가 없어, winit 의 `WindowAttributes` 훅으로 직접 넣어야 한다.
/// Wayland·X11 확장의 `with_name()` 은 둘 다 같은 필드(`platform_specific.name`)를
/// 쓰므로 한 번만 호출하면 두 세션 모두 커버된다.
///
/// 실패해도 진행한다 — 아이콘이 기본값으로 뜰 뿐 설정 창 자체는 멀쩡히 동작하므로,
/// 여기서 종료하면 "아이콘 때문에 설정을 못 여는" 더 나쁜 상태가 된다.
#[cfg(target_os = "linux")]
fn install_backend_with_app_id() {
    use i_slint_backend_winit::winit::platform::wayland::WindowAttributesExtWayland;

    // 렌더러 이름은 **feature 이름이 아니라 백엔드가 매칭하는 짧은 이름**이다
    // ("renderer-skia" 는 인식되지 않아 경고를 내고 폴백한다 — lib.rs 의 `Some("skia")` 갈래).
    let backend = match i_slint_backend_winit::Backend::builder()
        .with_renderer_name("skia")
        .with_window_attributes_hook(|attrs| attrs.with_name(APP_ID, ""))
        .build()
    {
        Ok(b) => b,
        Err(e) => {
            eprintln!("[unim-settings] winit 백엔드 생성 실패 — 기본 백엔드로 진행한다: {e}");
            return;
        }
    };
    if let Err(e) = slint::platform::set_platform(Box::new(backend)) {
        eprintln!("[unim-settings] 백엔드 등록 실패 — 기본 백엔드로 진행한다: {e}");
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
        eprintln!("[unim-settings] winit 백엔드 준비 실패 — 기본 백엔드로 진행한다: {e}");
    }
}

/// 백엔드 선택(양 플랫폼 winit-skia 고정). 창을 만들기 전에 한 번 부른다. 설정 창과
/// 상용구 등록 창(`--snippet-add`)이 같은 설정을 쓴다.
pub(crate) fn init_slint_backend() {
    // 백엔드는 양 플랫폼 공통 winit-skia 고정이다. Qt 백엔드는 Cargo.toml 에서
    // 컴파일 자체를 제외했다 — Slint 의 Qt 의존은 하드 링크라 포함하는 순간 GTK
    // 데스크톱 사용자에게 libQt6 런타임을 강제하게 돼 UNIM 컨셉과 상충한다.
    // Skia 렌더러 명시 이유: 기본 FemtoVG 는 힌팅이 없어 작은 한글(14px) 획 굵기가
    // 불균일하고, Skia 는 네이티브(FreeType/DirectWrite) 글리프 힌팅을 탄다.
    // 설정앱 내 한글 입력은 X11=XIM / Wayland=text-input-v3 경로를 탄다.
    // SLINT_BACKEND 형식은 "<backend>-<renderer>". 사용자/개발자가 이미
    // 지정했다면(예: 디버깅용 winit-software) 존중한다.
    // SAFETY: SettingsWindow::new() 이전, 단일 스레드 진입부에서만 호출한다.
    if std::env::var("SLINT_BACKEND").is_err() {
        unsafe { std::env::set_var("SLINT_BACKEND", "winit-skia") };

        // Linux 한정: 같은 조건에서 백엔드를 직접 만들어 창의 app_id 를 박는다.
        // 환경변수 경로와 결과(winit + skia)는 동일하고, app_id 지정만 추가된다.
        // 사용자가 SLINT_BACKEND 를 직접 지정한 경우에는 그 선택을 존중해 건드리지
        // 않는다(디버깅용 winit-software 등이 이 블록에 막히면 안 된다).
        #[cfg(target_os = "linux")]
        install_backend_with_app_id();
        #[cfg(windows)]
        install_backend_with_ime_hook();
    }
}
