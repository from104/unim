//! 문서 종류(CUAS·크로미움·표준) 판정과 앞 창 프로세스 이름

use std::sync::Arc;
use windows::core::PWSTR;
use windows::Win32::Foundation::{HWND, CloseHandle};
use windows::Win32::UI::TextServices::ITfContext;
use unim::config::Config;
use unim::input_engine::InputEngine;
use unim::snippet::SnippetIndex;


// ── 단어별 preedit Phase 3a: Word 전용 게이트 헬퍼 ──

/// 포그라운드 창의 프로세스 실행파일 basename(소문자)을 반환한다.
///
/// `GetForegroundWindow → GetWindowThreadProcessId → OpenProcess(QUERY_LIMITED)
/// → QueryFullProcessImageNameW` 경로. 어느 단계든 실패하면 `None` 을 반환하고
/// 호출부는 syllable 모드로 안전 폴백한다(무회귀). 핸들은 read-only 조회 직후
/// `CloseHandle` 로 즉시 반납한다.
pub(super) fn foreground_process_basename() -> Option<String> {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let hwnd = unsafe { GetForegroundWindow() };
    process_basename_for_hwnd(hwnd)
}

pub(crate) const DOC_UNKNOWN: u8 = 0;

pub(crate) const DOC_CUAS: u8 = 1;

pub(crate) const DOC_CHROMIUM: u8 = 2;

/// 정식 TSF 문서(메모장·Word): REGISTERED 있고 TRANSITORY 없음. 조합 selection 을 끝-caret 으로
/// 둬도 안전하다고 **양성 확인**된 경우만이다(그 밖은 `DOC_UNKNOWN` → 전체 range 유지).
pub(crate) const DOC_STANDARD: u8 = 3;

/// 문서 정적 플래그로 문서 종류를 가른다(2026-11-19 VM 실측, `TS_STATUS.dwStaticFlags`).
///
/// | 문서 | static |
/// |---|---|
/// | Telegram(Qt)·UNIM 설정(Slint/winit)·Win32 Edit — IMM32 앱의 CUAS 문서 | 0x4 |
/// | Chrome 입력란·주소창(Chromium 자체 TSF 스토어) | 0xC |
/// | Word | 0x2 · 메모장 0x12 (→ `DOC_STANDARD`: REGISTERED 있고 TRANSITORY 없음) |
///
/// TRANSITORY(0x4)만 있고 NOHIDDENTEXT(0x8)가 없으면 CUAS, 둘 다 있으면 Chromium(자체 스토어가
/// 두 비트를 함께 켠다). 그 밖·조회 실패는 모름 — 호출부는 종전 동작을 유지한다(hwp·카톡 미실측).
/// dynamic 상위 비트는 문서화되지 않은 값이라 쓰지 않는다.
pub(crate) fn classify_doc(context: &ITfContext) -> u8 {
    match unsafe { context.GetStatus() } {
        Ok(st) => doc_kind_from_static(st.dwStaticFlags),
        Err(_) => DOC_UNKNOWN,
    }
}

/// `classify_doc` 의 순수 판정부.
pub(crate) fn doc_kind_from_static(flags: u32) -> u8 {
    use windows::Win32::UI::TextServices::{TS_SS_NOHIDDENTEXT, TS_SS_TRANSITORY};
    // TS_SS_REGISTERED(0x2) — windows crate 에 상수가 없어 값으로 둔다(MS 문서: TS_SS_REGISTERED = 0x2).
    const TS_SS_REGISTERED: u32 = 0x2;
    match (flags & TS_SS_TRANSITORY != 0, flags & TS_SS_NOHIDDENTEXT != 0) {
        (true, false) => DOC_CUAS,
        (true, true) => DOC_CHROMIUM,
        (false, _) if flags & TS_SS_REGISTERED != 0 => DOC_STANDARD,
        _ => DOC_UNKNOWN,
    }
}

/// 마우스 버튼(왼쪽·오른쪽·가운데)이 눌려 있는지 — 이 스레드의 동기 상태 또는 물리(비동기)
/// 상태. 앱이 클릭으로 조합을 확정할 때 `OnCompositionTerminated` 는 버튼-다운 메시지를 꺼내기
/// 전에 불릴 수 있어(Telegram 실측: 동기 0, 비동기 0x8001) 둘 다 본다.
pub(super) fn mouse_button_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, GetKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
    };
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|vk| unsafe {
        GetKeyState(i32::from(vk.0)) < 0 || (GetAsyncKeyState(i32::from(vk.0))).cast_unsigned() & 0x8000 != 0
    })
}

/// 포커스 창의 최상위 창이 비편집 보조 창(말풍선·툴 창)인지 판정한다.
///
/// `WS_EX_TOOLWINDOW` 이거나, 소유 창이 있는 캡션 없는 팝업이면 보조 창이다. Chrome 의
/// 말풍선(복원·번역·비밀번호 저장 등)은 소유 팝업 + 툴 창(실측 style 0x96000000,
/// ex 0x00200080)이고, Telegram 주 창은 `WS_POPUP` 이라도 소유 창이 없고 캡션이 있어
/// (0x96cf0000) 보조 창이 아니다. 조회 실패는 false(종전 동작 유지).
pub(super) fn is_auxiliary_window(hwnd: HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetWindow, GetWindowLongW, GA_ROOT, GWL_EXSTYLE, GWL_STYLE, GW_OWNER,
        WS_CAPTION, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    unsafe {
        if hwnd.0 as isize == 0 {
            return false;
        }
        let root = GetAncestor(hwnd, GA_ROOT);
        let top = if root.0 as isize == 0 { hwnd } else { root };
        let style = (GetWindowLongW(top, GWL_STYLE)).cast_unsigned();
        let ex = (GetWindowLongW(top, GWL_EXSTYLE)).cast_unsigned();
        if ex & WS_EX_TOOLWINDOW.0 != 0 {
            return true;
        }
        let owned = GetWindow(top, GW_OWNER).is_ok_and(|h| h.0 as isize != 0);
        owned && style & WS_POPUP.0 != 0 && style & WS_CAPTION.0 != WS_CAPTION.0
    }
}

/// 엔진을 새로 만들 때마다 부르는 상용구 설정 — 트리거·단축키(`set_snippet_config`), 색인, 교체·
/// 등록 능력. 켜기(`set_snippet_enabled`)는 앱 제외·색인 유무를 보는 `reapply_snippet_gate` 가 정한다.
/// 능력 둘은 TSF 가 항상 갖는다: 교체는 `replace_surrounding` 경로, 등록은 설정 앱 실행이다.
pub(super) fn setup_snippet_engine(engine: &mut InputEngine, config: &Config, index: &Arc<SnippetIndex>) {
    engine.set_snippet_config(config);
    engine.set_snippet_index(index.clone());
    engine.set_snippet_replace_capable(true);
    engine.set_snippet_register_capable(true);
}

/// 주어진 창(HWND)의 프로세스 실행파일 basename(소문자)을 반환한다.
///
/// `foreground_process_basename` 의 본체. 매-키 Word 게이트가 미리 얻어둔 포그라운드
/// HWND 를 그대로 넘겨 `GetForegroundWindow` 재호출을 피한다(메모이즈 일관성). HWND 가
/// 0 이거나 어느 단계든 실패하면 `None` 을 반환해 호출부가 syllable 로 안전 폴백한다
/// (무회귀). 핸들은 read-only 조회 직후 `CloseHandle` 로 즉시 반납한다.
pub(super) fn process_basename_for_hwnd(hwnd: HWND) -> Option<String> {
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

    unsafe {
        if hwnd.0 as isize == 0 {
            return None;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&raw mut pid));
        if pid == 0 {
            return None;
        }
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let res =
            QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &raw mut len);
        // read-only 조회 끝 — 핸들 즉시 반납(이후 분기와 무관하게).
        let _ = CloseHandle(handle);
        res.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        let base = path
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(path.as_str())
            .to_ascii_lowercase();
        if base.is_empty() {
            None
        } else {
            Some(base)
        }
    }
}

#[cfg(test)]
mod doc_kind_tests {
    use super::*;

    #[test]
    fn classifies_measured_static_flags() {
        assert_eq!(doc_kind_from_static(0x4), DOC_CUAS); // Telegram·Slint·Win32 Edit
        assert_eq!(doc_kind_from_static(0xC), DOC_CHROMIUM); // Chrome 입력란
        assert_eq!(doc_kind_from_static(0x2), DOC_STANDARD); // Word
        assert_eq!(doc_kind_from_static(0x12), DOC_STANDARD); // 메모장
        assert_eq!(doc_kind_from_static(0x10), DOC_UNKNOWN); // REGISTERED 없음 → 모름
        assert_eq!(doc_kind_from_static(0x0), DOC_UNKNOWN);
    }
}
