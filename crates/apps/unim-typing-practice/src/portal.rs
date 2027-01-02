//! 지문 파일 고르기.
//!
//! Slint 에는 파일 대화상자가 없다.
//! - Linux: XDG Desktop Portal(FileChooser.OpenFile). GTK 판의 `gtk::FileDialog` 도 GNOME 에서는
//!   같은 포털을 거치므로 사용자가 보는 창은 같다. 포털이 없으면 zenity 로 한 번 더 시도한다.
//! - Windows: 셸의 공용 파일 열기 대화상자(`IFileOpenDialog`).
//!
//! 호출은 막히는(blocking) 방식이라 반드시 작업 스레드에서 부른다.

use std::path::PathBuf;

#[cfg(target_os = "linux")]
use std::collections::HashMap;
#[cfg(target_os = "linux")]
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

/// 사용자가 고른 파일 경로. 취소했으면 `Ok(None)`.
#[cfg(target_os = "linux")]
pub fn pick_text_file(title: &str, filter_name: &str) -> Result<Option<PathBuf>, String> {
    match pick_via_portal(title, filter_name) {
        Ok(r) => Ok(r),
        Err(portal_err) => pick_via_zenity(title).map_err(|e| format!("{portal_err}; {e}")),
    }
}

/// 사용자가 고른 파일 경로. 취소했으면 `Ok(None)`.
#[cfg(windows)]
pub fn pick_text_file(title: &str, filter_name: &str) -> Result<Option<PathBuf>, String> {
    win::pick(title, filter_name)
}

#[cfg(windows)]
mod win {
    use std::path::PathBuf;

    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::ERROR_CANCELLED;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, SIGDN_FILESYSPATH,
    };

    /// 이 작업 스레드에 COM(STA)을 켜고, 끝나면 끈다.
    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    pub fn pick(title: &str, filter_name: &str) -> Result<Option<PathBuf>, String> {
        let err = |e: windows::core::Error| format!("IFileOpenDialog: {e}");
        let inited = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        let _com = ComGuard(inited.is_ok());
        unsafe {
            let dlg: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).map_err(err)?;
            let opts = dlg.GetOptions().map_err(err)?;
            dlg.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST).map_err(err)?;
            let name = HSTRING::from(filter_name);
            let spec = HSTRING::from("*.txt");
            let filters = [COMDLG_FILTERSPEC {
                pszName: PCWSTR(name.as_ptr()),
                pszSpec: PCWSTR(spec.as_ptr()),
            }];
            dlg.SetFileTypes(&filters).map_err(err)?;
            dlg.SetTitle(&HSTRING::from(title)).map_err(err)?;
            if let Err(e) = dlg.Show(None) {
                // 사용자가 취소하면 HRESULT_FROM_WIN32(ERROR_CANCELLED).
                if e.code() == ERROR_CANCELLED.to_hresult() {
                    return Ok(None);
                }
                return Err(err(e));
            }
            let item = dlg.GetResult().map_err(err)?;
            let raw = item.GetDisplayName(SIGDN_FILESYSPATH).map_err(err)?;
            let path = raw.to_string().map_err(|e| e.to_string());
            CoTaskMemFree(Some(raw.0 as *const _));
            Ok(Some(PathBuf::from(path?)))
        }
    }
}

#[cfg(target_os = "linux")]
fn pick_via_portal(title: &str, filter_name: &str) -> Result<Option<PathBuf>, String> {
    // 요청마다 다른 토큰을 쓴다(포털 규약).
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    let err = |e: zbus::Error| e.to_string();
    let conn = zbus::blocking::Connection::session().map_err(err)?;
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let token = format!("unim_typing_{}_{seq}", std::process::id());
    let sender = conn
        .unique_name()
        .ok_or("no unique name")?
        .trim_start_matches(':')
        .replace('.', "_");
    let req_path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");

    // 응답 신호를 먼저 구독해야 빠른 응답을 놓치지 않는다.
    let req = zbus::blocking::Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        req_path.as_str(),
        "org.freedesktop.portal.Request",
    )
    .map_err(err)?;
    let mut responses = req.receive_signal("Response").map_err(err)?;

    let filters: Vec<(String, Vec<(u32, String)>)> =
        vec![(filter_name.to_string(), vec![(0, "*.txt".to_string())])];
    let mut opts: HashMap<&str, Value> = HashMap::new();
    opts.insert("handle_token", Value::from(token.as_str()));
    opts.insert("modal", Value::from(true));
    opts.insert("filters", Value::from(filters));

    let chooser = zbus::blocking::Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.FileChooser",
    )
    .map_err(err)?;
    let _handle: OwnedObjectPath = chooser
        .call("OpenFile", &("", title, opts))
        .map_err(err)?;

    let msg = responses.next().ok_or("portal closed")?;
    let (code, results): (u32, HashMap<String, OwnedValue>) =
        msg.body().deserialize().map_err(|e| e.to_string())?;
    if code != 0 {
        return Ok(None);
    }
    let uris: Vec<String> = results
        .get("uris")
        .and_then(|v| Vec::<String>::try_from(v.try_clone().ok()?).ok())
        .unwrap_or_default();
    Ok(uris.first().and_then(|u| file_uri_to_path(u)))
}

#[cfg(target_os = "linux")]
fn pick_via_zenity(title: &str) -> Result<Option<PathBuf>, String> {
    let out = std::process::Command::new("zenity")
        .arg("--file-selection")
        .arg("--file-filter=*.txt")
        .arg(format!("--title={title}"))
        .output()
        .map_err(|e| format!("zenity: {e}"))?;
    // zenity 는 취소에 1 을 돌려준다. 그 밖의 실패(표시 장치 오류 등)는 알린다.
    match out.status.code() {
        Some(0) => {}
        Some(1) => return Ok(None),
        _ => {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!("zenity: {}", err.lines().next().unwrap_or("failed")));
        }
    }
    // 끝의 줄바꿈만 떼고, 경로의 앞뒤 공백·비 UTF-8 바이트는 그대로 둔다.
    let mut bytes = out.stdout;
    while matches!(bytes.last(), Some(b'\n' | b'\r')) {
        bytes.pop();
    }
    if bytes.is_empty() {
        return Ok(None);
    }
    Ok(Some(bytes_to_path(bytes)))
}

#[cfg(target_os = "linux")]
fn bytes_to_path(bytes: Vec<u8>) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(std::ffi::OsString::from_vec(bytes))
}


#[cfg(target_os = "linux")]
/// `file:///a/b%20c.txt` → `/a/b c.txt`. `file://localhost/…` 도 받는다.
/// 다른 호스트·상대 경로·깨진 `%` 표기·NUL 은 None.
fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3)?;
            let hex = std::str::from_utf8(hex).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    if out.contains(&0) {
        return None;
    }
    Some(bytes_to_path(out))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::file_uri_to_path;
    use std::path::PathBuf;

    #[test]
    fn decodes_percent_escapes() {
        assert_eq!(
            file_uri_to_path("file:///tmp/a%20b/%ED%95%9C.txt"),
            Some(PathBuf::from("/tmp/a b/한.txt"))
        );
        assert_eq!(file_uri_to_path("https://x/y"), None);
        assert_eq!(file_uri_to_path("file:///end%41"), Some(PathBuf::from("/endA")));
    }

    #[test]
    fn rejects_remote_and_broken_uris() {
        assert_eq!(file_uri_to_path("file://localhost/tmp/a.txt"), Some(PathBuf::from("/tmp/a.txt")));
        assert_eq!(file_uri_to_path("file://remote/share/a.txt"), None);
        assert_eq!(file_uri_to_path("file:///bad%4"), None);
        assert_eq!(file_uri_to_path("file:///bad%zz"), None);
        assert_eq!(file_uri_to_path("file:///nul%00x"), None);
    }
}
