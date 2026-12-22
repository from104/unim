//! 음성 인식 쪽(unim-asr 의 엔진 등록 목록·파이프라인)과 인식 엔진 사이의 약속.
//!
//! 엔진 크레이트는 이 크레이트에만 기댄다. 파이프라인·설정·다른 엔진을 알지 못한다.
//! 엔진 하나는 [`Engine`] 을 구현한 `static` 값 하나로 드러나고, unim-asr 의 등록 목록에
//! 한 줄로 들어간다. 엔진이 하는 일은 셋이다.
//! - 이 파일(과 카탈로그가 준 모델 종류)을 올릴 수 있는가 ([`Engine::claims`])
//! - 올리기 ([`Engine::load`]) → [`SpeechEngine`]
//! - 이 엔진이 쓸 수 있는 연산 장치 ([`Engine::gpu_devices`])
//!
//! 소리는 16 kHz mono f32 다([`SAMPLE_RATE`]). 엔진은 말 구간 하나를 통째로 받는다
//! ([`SpeechEngine::recognize`]). 소리를 받는 대로 글을 내는 엔진이 들어오면 이 trait 에 기본 구현이 있는
//! 메서드를 더한다 — 지금 엔진들은 고치지 않아도 된다.

use std::path::Path;

/// 엔진이 받는 소리의 표본률(Hz). 한 채널, f32.
pub const SAMPLE_RATE: u32 = 16_000;

/// 한 번 인식한 결과.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Recognized {
    pub text: String,
    /// 계산 시간(ms) — 로드·예열 제외. RTF 계산에 쓴다.
    pub compute_ms: f32,
    /// 낱말별 시각. [`Timestamps::Word`] 를 청했고 모델이 낼 때만 찬다.
    pub words: Vec<Word>,
    /// 구간(문장)별 시각. [`Timestamps::Segment`]·[`Timestamps::Word`] 를 청했고 모델이 낼 때만 찬다.
    pub segments: Vec<Word>,
    /// 출력이 상한에 닿거나 같은 말을 되풀이해 멈춰서 앞부분만 나왔다.
    pub partial: bool,
}

/// 시각이 붙은 글 조각(낱말 또는 구간). 시각은 인식에 넣은 `pcm` 의 처음부터 센 ms 다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Word {
    pub text: String,
    pub t0_ms: u32,
    pub t1_ms: u32,
}

/// 결과에 붙일 시각.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Timestamps {
    #[default]
    None,
    Segment,
    Word,
}

/// 인식 한 번의 옵션. 기본값은 [`SpeechEngine::recognize`] 와 같다(설정한 옵션 그대로, 시각 없음).
#[derive(Debug, Clone, Copy, Default)]
pub struct RecognizeOptions<'a> {
    /// 이번 구간의 언어(ISO 639-1). `None` 은 [`SpeechEngine::set_prefs`] 로 정한 언어.
    pub language: Option<&'a str>,
    /// 켜 두면 실행 중에 멈출 수 있다. 멈추면 [`AsrError::Cancelled`].
    pub cancel: Option<&'a CancelToken>,
    pub timestamps: Timestamps,
}

/// 실행 중 인식을 멈추는 표. 복제본끼리 같은 상태를 나눈다.
///
/// 엔진은 실행하는 동안 [`CancelToken::on_cancel`] 로 멈춤 신호를 받아 자기 라이브러리의 멈춤 장치에
/// 잇는다. 신호를 받을 길이 없는 엔진은 구간 하나를 다 돌린 뒤 [`CancelToken::is_cancelled`] 를 본다.
#[derive(Clone, Default)]
pub struct CancelToken {
    inner: std::sync::Arc<CancelInner>,
}

#[derive(Default)]
struct CancelInner {
    flag: std::sync::atomic::AtomicBool,
    hooks: std::sync::Mutex<Vec<CancelHook>>,
    next_id: std::sync::atomic::AtomicU64,
}

/// 걸어 둔 알림 하나. `fired` 는 한 번 멈춤에 한 번만 부르게 한다(`cancel` 과 `on_cancel` 이 겹칠 때).
#[derive(Clone)]
struct CancelHook {
    id: u64,
    f: std::sync::Arc<dyn Fn() + Send + Sync>,
    fired: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl CancelHook {
    fn fire(&self) {
        if !self.fired.swap(true, std::sync::atomic::Ordering::SeqCst) {
            (self.f)();
        }
    }
}

impl std::fmt::Debug for CancelToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CancelToken").field("cancelled", &self.is_cancelled()).finish()
    }
}

impl CancelToken {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
    fn hooks(&self) -> std::sync::MutexGuard<'_, Vec<CancelHook>> {
        self.inner.hooks.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    /// 멈추라고 알린다. 걸어 둔 알림을 모두 부른다. 알림은 잠금을 놓은 뒤 부르므로 알림 안에서 다른 표를
    /// 멈추거나 알림을 걸고 풀어도 된다.
    pub fn cancel(&self) {
        self.inner.flag.store(true, std::sync::atomic::Ordering::SeqCst);
        let hooks = self.hooks().clone();
        for h in hooks {
            h.fire();
        }
    }
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.inner.flag.load(std::sync::atomic::Ordering::SeqCst)
    }
    /// 다시 쓰려고 멈춤 상태를 지운다. 걸려 있는 알림은 다음 멈춤 때 다시 불린다.
    pub fn reset(&self) {
        self.inner.flag.store(false, std::sync::atomic::Ordering::SeqCst);
        for h in self.hooks().iter() {
            h.fired.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
    /// 멈추라는 알림을 받을 함수를 건다. 이미 멈췄으면 곧바로 한 번 부른다. 돌려받은 값을 버리면 풀린다.
    pub fn on_cancel(&self, hook: impl Fn() + Send + Sync + 'static) -> CancelHookGuard {
        let id = self.inner.next_id.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let h = CancelHook { id, f: std::sync::Arc::new(hook), fired: std::sync::Arc::default() };
        self.hooks().push(h.clone());
        // 거는 사이에 멈췄으면 `cancel` 이 이 알림을 못 봤을 수 있다. 두 번 불리지는 않는다(`fired`).
        if self.is_cancelled() {
            h.fire();
        }
        CancelHookGuard { token: self.clone(), id }
    }
}

/// [`CancelToken::on_cancel`] 로 건 알림. 버리면 풀린다.
#[must_use = "버리면 알림이 곧바로 풀린다"]
pub struct CancelHookGuard {
    token: CancelToken,
    id: u64,
}

impl Drop for CancelHookGuard {
    fn drop(&mut self) {
        self.token.hooks().retain(|h| h.id != self.id);
    }
}

/// 구간 하나만 실패한 까닭.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SegmentError {
    /// 구간이 모델이 받는 최소 길이보다 짧다.
    TooShort,
    /// 구간이 모델이 한 번에 받는 길이보다 길다.
    TooLong,
    /// 출력이 상한에 닿거나 되풀이로 멈췄는데 살릴 글이 없다.
    NoOutput,
    /// 그 밖의 실행 실패.
    Other(String),
}

/// 인식 실패.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsrError {
    /// 이 구간만 실패했다. 다음 구간은 계속 돌릴 수 있다.
    Segment(SegmentError),
    /// [`RecognizeOptions::cancel`] 로 멈췄다.
    Cancelled,
    /// 엔진이 망가졌다(장치 상실·메모리 부족 등). 모델을 다시 올려야 한다.
    Fatal(String),
}

impl std::fmt::Display for AsrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AsrError::Segment(SegmentError::TooShort) => f.write_str("구간이 너무 짧다"),
            AsrError::Segment(SegmentError::TooLong) => f.write_str("구간이 너무 길다"),
            AsrError::Segment(SegmentError::NoOutput) => f.write_str("출력이 멈췄고 살릴 글이 없다"),
            AsrError::Segment(SegmentError::Other(m)) => write!(f, "인식 실패: {m}"),
            AsrError::Cancelled => f.write_str("멈춤"),
            AsrError::Fatal(m) => write!(f, "엔진 오류: {m}"),
        }
    }
}

impl std::error::Error for AsrError {}

/// 연산 장치 선호. 엔진이 해석한다(GPU 를 모르는 엔진은 셋 다 CPU 로 돈다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevicePref {
    /// GPU 가 있으면 GPU, 없으면 CPU.
    Auto,
    Gpu,
    Cpu,
}

/// 엔진이 쓸 수 있는 GPU 한 대.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuDevice {
    /// 엔진이 붙인 종류 이름(예 `Vulkan0`)
    pub kind: String,
    pub description: String,
    /// CPU 에 붙은 내장 그래픽
    pub integrated: bool,
}

/// 모델 올리기 요청.
#[derive(Debug, Clone, Copy)]
pub struct LoadRequest<'a> {
    /// 모델의 주 파일. 여러 파일 모델은 같은 폴더에 나머지가 있다.
    pub path: &'a Path,
    /// 카탈로그 항목이 적어 둔 모델 종류(엔진만 해석하는 값). 카탈로그 밖 파일이면 `None`.
    pub kind: Option<&'a str>,
    /// 언어 힌트(ISO 639-1, 예 `ko`). 쓰지 않는 엔진은 무시한다.
    pub language: &'a str,
    pub device: DevicePref,
}

/// 올라간 모델이 할 수 있는 것. 모르는 엔진은 빈 값(아무것도 못 함)이다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelCaps {
    /// 숫자 변환(ITN)을 켜고 끌 수 있다.
    pub itn: bool,
    /// 언어를 주지 않으면 스스로 판별한다.
    pub lang_detect: bool,
    /// 알아듣는 언어(ISO 639-1). 비어 있으면 모른다.
    pub languages: Vec<String>,
}

/// 실행마다 바꿀 수 있는 인식 옵션. 모델을 다시 올리지 않고 바꾼다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunPrefs {
    /// 언어(ISO 639-1). `None` 은 모델이 판별한다(판별을 못 하는 모델은 올릴 때의 언어를 그대로 쓴다).
    pub language: Option<String>,
    /// 숫자 변환. `None` 은 모델 기본값. 스위치가 없는 모델은 무시한다.
    pub itn: Option<bool>,
}

impl Default for RunPrefs {
    fn default() -> Self {
        Self { language: Some("ko".to_string()), itn: None }
    }
}

/// 올라간 모델 하나.
pub trait SpeechEngine {
    /// 한 구간(16 kHz mono f32)을 인식한다.
    ///
    /// # Errors
    ///
    /// 실패하면 까닭을 적은 문자열을 돌려준다.
    fn recognize(&mut self, pcm: &[f32]) -> Result<Recognized, String>;
    /// 실제로 올라간 연산 장치 이름(로그용).
    fn backend_name(&self) -> String;
    /// 이 모델이 할 수 있는 것.
    fn capabilities(&self) -> ModelCaps {
        ModelCaps::default()
    }
    /// 다음 구간부터 쓸 옵션. 모델이 못 하는 옵션은 무시하고, 무시한 까닭을 돌려준다(로그용).
    fn set_prefs(&mut self, _prefs: &RunPrefs) -> Vec<String> {
        Vec::new()
    }
    /// 이번 구간만의 옵션으로 인식한다. 기본 구현은 언어를 무시하고 [`recognize`](Self::recognize) 를
    /// 부른다 — 시각은 비우고, 멈춤은 구간 앞뒤로만 본다. 실패는 모두 [`AsrError::Segment`] 다.
    ///
    /// # Errors
    ///
    /// 실패하면 `AsrError` 를 돌려준다.
    fn recognize_with(&mut self, pcm: &[f32], o: &RecognizeOptions) -> Result<Recognized, AsrError> {
        if o.cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(AsrError::Cancelled);
        }
        let r = self.recognize(pcm).map_err(|e| AsrError::Segment(SegmentError::Other(e)))?;
        if o.cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(AsrError::Cancelled);
        }
        Ok(r)
    }
}

/// 인식 엔진 하나. 구현은 엔진 크레이트의 `static` 값이다.
pub trait Engine: Sync {
    /// 설정·카탈로그가 쓰는 엔진 id(소문자, 예 `transcribe-cpp`). 한 번 정하면 바꾸지 않는다.
    fn id(&self) -> &'static str;
    /// 카탈로그 밖 파일(`--model`·`local:`)을 이 엔진이 올릴 수 있는가. `kind` 는 카탈로그가 준 값.
    fn claims(&self, path: &Path, kind: Option<&str>) -> bool;
    /// 모델을 올리고 예열까지 마친다.
    ///
    /// # Errors
    ///
    /// 실패하면 까닭을 적은 문자열을 돌려준다.
    fn load(&self, req: &LoadRequest) -> Result<Box<dyn SpeechEngine>, String>;
    /// 이 엔진이 쓸 수 있는 GPU. GPU 를 쓰지 않는 엔진은 빈 목록.
    fn gpu_devices(&self) -> Vec<GpuDevice> {
        Vec::new()
    }
    /// 엔진 라이브러리의 진단 출력을 끈다.
    fn quiet_logs(&self) {}
}

/// 등록 목록에서 id 로 엔진을 찾는다.
pub fn find<'a>(engines: &[&'a dyn Engine], id: &str) -> Option<&'a dyn Engine> {
    engines.iter().copied().find(|e| e.id() == id)
}

/// 이 경로를 맡겠다는 첫 엔진.
pub fn claimant<'a>(engines: &[&'a dyn Engine], path: &Path, kind: Option<&str>) -> Option<&'a dyn Engine> {
    engines.iter().copied().find(|e| e.claims(path, kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Echo;
    struct EchoModel;
    impl SpeechEngine for EchoModel {
        fn recognize(&mut self, pcm: &[f32]) -> Result<Recognized, String> {
            Ok(Recognized { text: pcm.len().to_string(), compute_ms: 0.0, ..Default::default() })
        }
        fn backend_name(&self) -> String {
            "echo".into()
        }
    }
    impl Engine for Echo {
        fn id(&self) -> &'static str {
            "echo"
        }
        fn claims(&self, path: &Path, _kind: Option<&str>) -> bool {
            path.extension().is_some_and(|x| x == "echo")
        }
        fn load(&self, _req: &LoadRequest) -> Result<Box<dyn SpeechEngine>, String> {
            Ok(Box::new(EchoModel))
        }
    }
    static ECHO: Echo = Echo;

    #[test]
    fn find_and_claim() {
        let list: [&dyn Engine; 1] = [&ECHO];
        assert!(find(&list, "echo").is_some());
        assert!(find(&list, "other").is_none());
        assert!(claimant(&list, Path::new("/m/a.echo"), None).is_some());
        assert!(claimant(&list, Path::new("/m/a.gguf"), None).is_none());
        let req = LoadRequest { path: Path::new("/m/a.echo"), kind: None, language: "ko", device: DevicePref::Cpu };
        let mut m = ECHO.load(&req).unwrap();
        assert_eq!(m.recognize(&[0.0; 3]).unwrap().text, "3");
        assert_eq!(ECHO.gpu_devices(), [] as [GpuDevice; 0]);
    }

    #[test]
    fn default_recognize_with_honours_cancel() {
        let list: [&dyn Engine; 1] = [&ECHO];
        let req = LoadRequest { path: Path::new("/m/a.echo"), kind: None, language: "ko", device: DevicePref::Cpu };
        let mut m = find(&list, "echo").unwrap().load(&req).unwrap();
        let o = RecognizeOptions::default();
        assert_eq!(m.recognize_with(&[0.0; 2], &o).unwrap().text, "2");
        let c = CancelToken::new();
        c.cancel();
        let o = RecognizeOptions { cancel: Some(&c), ..Default::default() };
        assert_eq!(m.recognize_with(&[0.0; 2], &o), Err(AsrError::Cancelled));
    }

    #[test]
    fn cancel_hooks_fire_and_unhook() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let n = Arc::new(AtomicUsize::new(0));
        let c = CancelToken::new();
        let n2 = n.clone();
        let g = c.on_cancel(move || {
            n2.fetch_add(1, Ordering::SeqCst);
        });
        c.clone().cancel();
        assert_eq!(n.load(Ordering::SeqCst), 1);
        drop(g);
        c.cancel();
        assert_eq!(n.load(Ordering::SeqCst), 1);
        // 이미 멈춘 표에 건 알림은 곧바로 불린다.
        let n3 = n.clone();
        let _g = c.on_cancel(move || {
            n3.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(n.load(Ordering::SeqCst), 2);
        c.reset();
        assert!(!c.is_cancelled());
    }

    #[test]
    fn hooks_may_reenter_tokens() {
        // 서로 잇는 두 표, 알림 안에서 알림 걸기·풀기 — 잠금을 쥔 채 부르면 교착한다.
        let a = CancelToken::new();
        let b = CancelToken::new();
        let (a2, b2) = (a.clone(), b.clone());
        let _ga = a.on_cancel(move || b2.cancel());
        let _gb = b.on_cancel(move || a2.cancel());
        a.cancel();
        assert!(a.is_cancelled() && b.is_cancelled());
        let c = CancelToken::new();
        let c2 = c.clone();
        let _g = c.on_cancel(move || {
            let inner = c2.on_cancel(|| {});
            drop(inner);
        });
        c.cancel();
    }

    #[test]
    fn hook_fires_once_per_cancel_and_again_after_reset() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let n = Arc::new(AtomicUsize::new(0));
        let c = CancelToken::new();
        let n2 = n.clone();
        let _g = c.on_cancel(move || {
            n2.fetch_add(1, Ordering::SeqCst);
        });
        c.cancel();
        c.cancel();
        assert_eq!(n.load(Ordering::SeqCst), 1);
        c.reset();
        c.cancel();
        assert_eq!(n.load(Ordering::SeqCst), 2);
    }
}
