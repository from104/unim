//! Windows 마이크 — WASAPI 공유 모드 캡처(이벤트 구동)와 장치 목록(`--list-mics`).
//!
//! `AUTOCONVERTPCM | SRC_DEFAULT_QUALITY` 로 **16 kHz mono f32 를 OS 가 만들어 준다** — 리샘플러가 필요 없다.
//! 장치는 `engine.voice.microphone`(엔드포인트 ID, 비면 기본 녹음 장치). 열기에 실패하면 이유를 한국어로 돌려주고
//! (`E_ACCESSDENIED` 는 마이크 권한 안내), 상태 기계가 그것을 로그에 남기고 `idle` 로 내려간다.
//! `UNIM_VOICE_CAPTURE_WAV=<wav>` 면 마이크 대신 그 wav 를 실시간 속도로 흘린다(`capture_fake.rs`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, PROPERTYKEY, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    eCapture, eConsole, IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, WAVEFORMATEX,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};

use crate::serve::{AudioSink, Recording};

const RATE: u32 = 16_000;
/// 한 조각 = 0.1초.
const CHUNK: usize = 1600;
/// 이만큼 계속 무음(전부 0)이면 경고 로그 — 음소거·권한·잘못 고른 장치.
const DEAD_AIR_WARN: Duration = Duration::from_secs(3);
const E_ACCESSDENIED: i32 = 0x8007_0005_u32.cast_signed();
/// 기본 마이크가 아예 없을 때 `GetDefaultAudioEndpoint` 가 내는 `HRESULT_FROM_WIN32(ERROR_NOT_FOUND)`.
const E_NOTFOUND: i32 = 0x8007_0490_u32.cast_signed();
const AUDCLNT_E_DEVICE_INVALIDATED: i32 = 0x8889_0004_u32.cast_signed();
const AUDCLNT_E_DEVICE_IN_USE: i32 = 0x8889_000A_u32.cast_signed();

/// `PKEY_Device_FriendlyName` — {a45c254e-df1c-4efd-8020-67d146a850e0}, 14.
const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: windows::core::GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

/// 마이크 권한 안내(설정 → 개인 정보 → 마이크).
pub const PERMISSION_MSG: &str = "마이크 권한이 꺼져 있어요 — Windows 설정 → 개인 정보 → 마이크";

/// COM 을 이 스레드에서 쓰는 동안 붙잡는다(드롭하면 해제).
struct ComGuard(bool);
impl ComGuard {
    fn new() -> ComGuard {
        // S_OK·S_FALSE 면 해제 짝이 필요하고, RPC_E_CHANGED_MODE 면 이미 다른 모드로 초기화돼 있어 그대로 쓴다.
        ComGuard(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn describe(e: &windows::core::Error, what: &str) -> String {
    match e.code().0 {
        E_ACCESSDENIED => PERMISSION_MSG.to_string(),
        AUDCLNT_E_DEVICE_IN_USE => format!("{what}: 다른 프로그램이 마이크를 독점하고 있어요"),
        AUDCLNT_E_DEVICE_INVALIDATED => format!("{what}: 마이크가 빠졌거나 바뀌었어요"),
        c => format!("{what}: {} (0x{:08X})", e.message().trim(), c.cast_unsigned()),
    }
}

/// 열기 실패의 종류 — `voice_error.kind`. 허브 막대가 이걸로 안내 글을 고른다.
fn classify(e: &windows::core::Error) -> &'static str {
    use crate::wire::voice_wire::error_kind::{MIC_BUSY, MIC_MISSING, MIC_OTHER, MIC_PERMISSION};
    match e.code().0 {
        E_ACCESSDENIED => MIC_PERMISSION,
        AUDCLNT_E_DEVICE_IN_USE => MIC_BUSY,
        AUDCLNT_E_DEVICE_INVALIDATED | E_NOTFOUND => MIC_MISSING,
        _ => MIC_OTHER,
    }
}

/// `describe` 에 종류 꼬리표를 붙인다(`serve::split_mic_error` 가 떼어 간다) — 마이크 열기 경로 전용.
fn open_err(e: &windows::core::Error, what: &str) -> String {
    crate::serve::tag_mic_error(classify(e), &describe(e, what))
}

fn pwstr_to_string(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let s = unsafe { p.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
    s
}

fn device_id(d: &IMMDevice) -> String {
    unsafe { d.GetId() }
        .map(pwstr_to_string)
        .unwrap_or_default()
}

fn friendly_name(d: &IMMDevice) -> String {
    let Ok(store) = (unsafe { d.OpenPropertyStore(STGM_READ) }) else {
        return String::new();
    };
    let Ok(mut pv) = (unsafe { store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME) }) else {
        return String::new();
    };
    let name = unsafe { PropVariantToStringAlloc(&raw const pv) }
        .map(pwstr_to_string)
        .unwrap_or_default();
    let _ = unsafe { PropVariantClear(&raw mut pv) };
    name
}

fn enumerator() -> Result<IMMDeviceEnumerator, windows::core::Error> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

/// 활성 녹음 장치 한 대.
pub struct MicInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// 활성 녹음 장치 목록(`--list-mics`). 이 스레드에서 COM 을 초기화한다.
pub fn list_mics() -> Result<Vec<MicInfo>, String> {
    let _com = ComGuard::new();
    let en = enumerator().map_err(|e| describe(&e, "장치 목록을 열지 못함"))?;
    let default_id = unsafe { en.GetDefaultAudioEndpoint(eCapture, eConsole) }
        .map(|d| device_id(&d))
        .unwrap_or_default();
    let coll = unsafe { en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) }
        .map_err(|e| describe(&e, "장치 목록을 읽지 못함"))?;
    let n = unsafe { coll.GetCount() }.map_err(|e| describe(&e, "장치 수를 읽지 못함"))?;
    let mut out = Vec::new();
    for i in 0..n {
        let Ok(d) = (unsafe { coll.Item(i) }) else {
            continue;
        };
        let id = device_id(&d);
        if id.is_empty() {
            continue;
        }
        let mut name = friendly_name(&d);
        if name.is_empty() {
            name.clone_from(&id);
        }
        let is_default = id == default_id;
        out.push(MicInfo {
            id,
            name,
            is_default,
        });
    }
    Ok(out)
}

/// 표시 이름 하나를 한 줄로(탭·줄바꿈 제거).
pub fn one_line(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

/// 열린 WASAPI 녹음. `stop` 은 스레드를 깨워 닫는다.
pub struct Capture {
    stop: Arc<AtomicBool>,
    stop_event: isize,
    thread: Option<std::thread::JoinHandle<()>>,
    label: String,
}

impl Recording for Capture {
    fn label(&self) -> String {
        self.label.clone()
    }
    fn stop(self: Box<Self>) {
        // 정리는 Drop 이 한다 — stop 을 부르지 않고 버려진 경우에도 스레드·이벤트가 남지 않게.
        drop(self);
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        unsafe {
            let _ = SetEvent(HANDLE(self.stop_event as *mut _));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        unsafe {
            let _ = CloseHandle(HANDLE(self.stop_event as *mut _));
        }
    }
}

/// 마이크를 연다(`mic` 은 엔드포인트 ID, 비면 기본). 열기 결과가 나올 때까지 기다렸다 돌아온다.
pub fn open(mic: &str, sink: AudioSink) -> Result<Box<dyn Recording>, String> {
    if let Some(path) = std::env::var_os("UNIM_VOICE_CAPTURE_WAV").filter(|p| !p.is_empty()) {
        let pcm = crate::audio::load_wav_16k_mono(std::path::Path::new(&path))?;
        let label = format!("가짜 마이크 {}", std::path::Path::new(&path).display());
        return Ok(Box::new(crate::capture_fake::FakeMic::start(
            label, pcm, sink,
        )));
    }
    let stop = Arc::new(AtomicBool::new(false));
    let stop_event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
        .map_err(|e| open_err(&e, "이벤트를 만들지 못함"))?;
    let stop_raw = stop_event.0 as isize;
    let (ready_tx, ready_rx) = mpsc::channel::<Result<String, String>>();
    let (mic_s, flag) = (mic.to_string(), stop.clone());
    let thread = std::thread::Builder::new()
        .name("unim-voice-capture".into())
        .spawn(move || capture_thread(&mic_s, &sink, &flag, stop_raw, &ready_tx))
        .map_err(|e| format!("캡처 스레드를 만들지 못함: {e}"))?;
    match ready_rx.recv_timeout(Duration::from_secs(10)) {
        Ok(Ok(label)) => Ok(Box::new(Capture {
            stop,
            stop_event: stop_raw,
            thread: Some(thread),
            label,
        })),
        Ok(Err(e)) => {
            let _ = thread.join();
            unsafe {
                let _ = CloseHandle(stop_event);
            }
            Err(e)
        }
        Err(_) => {
            // 열다가 멈췄다 — 스레드가 늦게라도 끝나면 스스로 정리하게 두고 실패로 본다.
            stop.store(true, Ordering::SeqCst);
            unsafe {
                let _ = SetEvent(stop_event);
            }
            Err("마이크를 여는 데 너무 오래 걸려요".to_string())
        }
    }
}

/// 열린 장치·클라이언트 묶음.
struct Opened {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    event: HANDLE,
    label: String,
}

fn open_device(mic: &str) -> Result<Opened, String> {
    let en = enumerator().map_err(|e| open_err(&e, "마이크 목록을 열지 못함"))?;
    let default = || unsafe { en.GetDefaultAudioEndpoint(eCapture, eConsole) };
    let (dev, named) = if mic.is_empty() {
        (
            default().map_err(|e| open_err(&e, "기본 마이크를 찾지 못함"))?,
            false,
        )
    } else {
        let wide: Vec<u16> = mic.encode_utf16().chain(std::iter::once(0)).collect();
        match unsafe { en.GetDevice(PCWSTR(wide.as_ptr())) } {
            // 꺼졌거나(비활성) 빠진 장치는 열어 봐야 실패한다 — 기본 마이크로 돌아간다(Linux 와 같은 정책).
            Ok(d) if unsafe { d.GetState() }.is_ok_and(|s| s == DEVICE_STATE_ACTIVE) => (d, true),
            _ => {
                eprintln!("unim-voice: 고른 마이크를 쓸 수 없어 기본 마이크로 듣습니다");
                (
                    default().map_err(|e| open_err(&e, "기본 마이크를 찾지 못함"))?,
                    false,
                )
            }
        }
    };
    let name = friendly_name(&dev);
    let client: IAudioClient = unsafe { dev.Activate(CLSCTX_ALL, None) }
        .map_err(|e| open_err(&e, "마이크를 열지 못함"))?;
    // 16 kHz mono f32 — 포맷을 OS 가 장치 포맷에서 변환해 준다.
    let fmt = WAVEFORMATEX {
        wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
        nChannels: 1,
        nSamplesPerSec: RATE,
        nAvgBytesPerSec: RATE * 4,
        nBlockAlign: 4,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
        | AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
    // 버퍼 0.2초(100 ns 단위). 이벤트 구동 공유 모드는 주기 0.
    unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &raw const fmt, None) }
        .map_err(|e| open_err(&e, "마이크를 열지 못함"))?;
    let event = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
        .map_err(|e| open_err(&e, "이벤트를 만들지 못함"))?;
    let setup = (|| -> Result<IAudioCaptureClient, windows::core::Error> {
        unsafe { client.SetEventHandle(event)? };
        unsafe { client.GetService::<IAudioCaptureClient>() }
    })();
    let capture = match setup {
        Ok(c) => c,
        Err(e) => {
            unsafe {
                let _ = CloseHandle(event);
            }
            return Err(open_err(&e, "마이크를 열지 못함"));
        }
    };
    let label = match (named, name.is_empty()) {
        (_, true) if mic.is_empty() => "기본 마이크".to_string(),
        (_, true) => "고른 마이크".to_string(),
        (_, false) => name,
    };
    Ok(Opened {
        client,
        capture,
        event,
        label,
    })
}

fn capture_thread(
    mic: &str,
    sink: &AudioSink,
    stop: &AtomicBool,
    stop_raw: isize,
    ready: &mpsc::Sender<Result<String, String>>,
) {
    let _com = ComGuard::new();
    let opened = match open_device(mic) {
        Ok(o) => o,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    if let Err(e) = unsafe { opened.client.Start() } {
        unsafe {
            let _ = CloseHandle(opened.event);
        }
        let _ = ready.send(Err(open_err(&e, "녹음을 시작하지 못함")));
        return;
    }
    let _ = ready.send(Ok(opened.label.clone()));
    let stop_event = HANDLE(stop_raw as *mut _);
    let ended_by_stop = pump(&opened, sink, stop, stop_event);
    unsafe {
        let _ = opened.client.Stop();
        let _ = CloseHandle(opened.event);
    }
    if !ended_by_stop {
        sink(None); // 장치가 빠지는 등 스스로 끊김 — 상태 기계가 끈다
    }
}

/// 조각을 모아 0.1초마다 `sink` 에 낸다. 멈춤 요청으로 끝났으면 `true`, 장치 오류로 끝났으면 `false`.
fn pump(o: &Opened, sink: &AudioSink, stop: &AtomicBool, stop_event: HANDLE) -> bool {
    let handles = [o.event, stop_event];
    let mut acc: Vec<f32> = Vec::with_capacity(CHUNK * 2);
    let mut last_sound = Instant::now();
    let mut warned = false;
    loop {
        if stop.load(Ordering::SeqCst) {
            return true;
        }
        // 이벤트는 약 10 ms 마다 온다. 0.5초 동안 안 오면 장치가 멎은 것 — 그래도 한 번 더 시도해 본다.
        let w = unsafe { WaitForMultipleObjects(&handles, false, 500) };
        if w.0 == WAIT_OBJECT_0.0 + 1 || stop.load(Ordering::SeqCst) {
            return true;
        }
        loop {
            let frames_avail = match unsafe { o.capture.GetNextPacketSize() } {
                Ok(n) => n,
                Err(e) => return device_error(&e),
            };
            if frames_avail == 0 {
                break;
            }
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            if let Err(e) = unsafe {
                o.capture
                    .GetBuffer(&raw mut data, &raw mut frames, &raw mut flags, None, None)
            } {
                return device_error(&e);
            }
            let n = frames as usize;
            if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data.is_null() {
                acc.resize(acc.len() + n, 0.0);
            } else {
                // SAFETY: GetBuffer 가 준 `frames` 프레임 × 4 바이트(f32 mono). ReleaseBuffer 전까지만 읽는다.
                let bytes = unsafe { std::slice::from_raw_parts(data, n * 4) };
                acc.extend(
                    bytes
                        .chunks_exact(4)
                        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
                );
            }
            let _ = unsafe { o.capture.ReleaseBuffer(frames) };
            while acc.len() >= CHUNK {
                let piece: Vec<f32> = acc.drain(..CHUNK).collect();
                if piece.iter().any(|s| s.abs() > 1e-7) {
                    last_sound = Instant::now();
                    warned = false;
                } else if !warned && last_sound.elapsed() >= DEAD_AIR_WARN {
                    warned = true;
                    eprintln!("unim-voice: 마이크 신호가 3초 넘게 0 입니다 — 음소거·마이크 권한·장치 선택을 확인하세요");
                }
                sink(Some(piece));
            }
        }
    }
}

fn device_error(e: &windows::core::Error) -> bool {
    eprintln!("unim-voice: 녹음 오류: {}", describe(e, "마이크"));
    false
}
