//! 상용구 데몬 배선 시험 — 엔진 워커에 요청을 직접 보내 키 프레임 응답을 본다.
//!
//! 확인하는 것: 확장 프레임이 확정을 억제하고 `(delete_chars, insert)` 교체 페이로드를 내는지,
//! Wayland 컨텍스트에만 바이트 수가 실리는지, 상용구 우선으로 오타 교정이 미뤄지는지,
//! `IBus` 호환 컨텍스트·제외 앱에서는 켜지지 않는지.

use std::sync::Once;

use tokio::sync::{mpsc, oneshot};
use unim::config::{Config, InputCategory};
use unim_dbus::engine_worker::spawn_engine_worker;
use unim_dbus::service::{EngineRequest, EngineResponse};

// evdev 키코드
const A: u32 = 30;
const D: u32 = 32;
const R: u32 = 19;
const K: u32 = 37;
const S: u32 = 31;
const U: u32 = 22;
const T: u32 = 20;
const H: u32 = 35;
const O: u32 = 24;
const W: u32 = 17;
const N: u32 = 49;
const PERIOD: u32 = 52;
const SPACE: u32 = 57;
const BACKSPACE: u32 = 14;
/// X11 수정자 마스크의 Shift.
const SHIFT_MASK: u32 = 1;

static ENV: Once = Once::new();

/// 시험 프로세스 전체가 같은 임시 설정 폴더와 `snippets.toml` 을 쓴다(워커는 시작할 때 읽는다).
fn init_env() {
    ENV.call_once(|| {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.keep();
        // SAFETY: 서버와 연결을 띄우기 전에 프로세스에서 한 번만 부른다.
        unsafe { std::env::set_var("HOME", &root) };
        unsafe { std::env::set_var("XDG_CONFIG_HOME", root.join("config")) };
        unsafe { std::env::set_var("XDG_DATA_HOME", root.join("data")) };
        let dir = root.join("config").join("unim");
        std::fs::create_dir_all(&dir).expect("config dir");
        std::fs::write(
            dir.join("snippets.toml"),
            "version = 1\n\n\
             [[snippet]]\nabbr = \"addr\"\ntext = \"서울시 종로구 😀\"\n\n\
             [[snippet]]\nabbr = \"dkssud\"\ntext = \"안녕하세요\"\n\n\
             [[snippet]]\nabbr = \"주소\"\ntext = \"서울\"\n",
        )
        .expect("snippets.toml");
    });
}

struct Harness {
    tx: mpsc::Sender<EngineRequest>,
    id: u32,
}

async fn setup(id: u32, window_id: &str, mutate: impl FnOnce(&mut Config)) -> Harness {
    init_env();
    let mut config = Config::default();
    config.engine.default_category = InputCategory::English;
    mutate(&mut config);
    let (notify_tx, _notify_rx) = mpsc::channel(16);
    let tx = spawn_engine_worker(config, notify_tx);
    let (r, rx) = oneshot::channel();
    tx.send(EngineRequest::CreateContext {
        id,
        window_id: window_id.to_string(),
        response: r,
    })
    .await
    .expect("CreateContext");
    rx.await.expect("CreateContext 응답");
    let (r, rx) = oneshot::channel();
    tx.send(EngineRequest::FocusIn {
        context_id: id,
        window_id: window_id.to_string(),
        response: r,
    })
    .await
    .expect("FocusIn");
    rx.await.expect("FocusIn 응답");
    Harness { tx, id }
}

impl Harness {
    async fn note_frontend(&self, name: &str) {
        self.tx
            .send(EngineRequest::NoteFrontend {
                context_id: self.id,
                name: name.to_string(),
            })
            .await
            .expect("NoteFrontend");
    }

    async fn key_with(&self, keycode: u32, state: u32) -> EngineResponse {
        let (r, rx) = oneshot::channel();
        self.tx
            .send(EngineRequest::ProcessKey {
                context_id: self.id,
                keyval: 0,
                keycode,
                state,
                response: r,
            })
            .await
            .expect("ProcessKey");
        rx.await.expect("ProcessKey 응답")
    }

    async fn reset(&self) -> Option<String> {
        let (r, rx) = oneshot::channel();
        self.tx
            .send(EngineRequest::Reset { context_id: self.id, response: r })
            .await
            .expect("Reset");
        rx.await.expect("Reset 응답")
    }

    async fn surrounding(&self, text: &str, cursor: u32) {
        self.tx
            .send(EngineRequest::SetSurroundingText {
                context_id: self.id,
                text: text.to_string(),
                cursor_pos: cursor,
                anchor_pos: cursor,
            })
            .await
            .expect("SetSurroundingText");
    }

    /// 키를 차례로 누르고 프레임마다의 응답을 모은다.
    async fn keys(&self, keycodes: &[u32]) -> Vec<EngineResponse> {
        let mut out = Vec::new();
        for &k in keycodes {
            out.push(self.key_with(k, 0).await);
        }
        out
    }
}

/// `addr..` — 두 번째 `.` 프레임이 확정을 억제하고 교체 페이로드만 낸다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expand_frame_suppresses_commit_and_yields_replacement() {
    let h = setup(1, "gtk4-test", |_| {}).await;
    let frames = h.keys(&[A, D, D, R, PERIOD, PERIOD]).await;
    for f in &frames[..5] {
        assert!(f.auto_typefix.is_none(), "확장 전에는 교체 없음");
    }
    let last = &frames[5];
    assert!(last.consumed);
    // 문서에는 "addr." 가 있고 두 번째 '.' 은 이번 확정이라 앱에 보내지 않는다.
    assert_eq!(
        last.auto_typefix,
        Some((5, "서울시 종로구 😀".to_string(), String::new()))
    );
    assert_eq!(last.commit, None, "트리거 글자 확정은 억제");
    assert_eq!(last.preedit, Some(String::new()));
    assert_eq!(last.auto_typefix_bytes, None, "GTK 컨텍스트에는 바이트 수를 싣지 않는다");
}

/// 순수 Wayland 컨텍스트에는 지울 글의 UTF-8 바이트 수가 실린다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wayland_context_gets_exact_delete_bytes() {
    let h = setup(2, "unim-wayland", |_| {}).await;
    h.note_frontend("Wayland").await;
    let frames = h.keys(&[A, D, D, R, PERIOD, PERIOD]).await;
    let last = &frames[5];
    assert_eq!(last.auto_typefix.as_ref().map(|a| a.0), Some(5));
    // "addr." 는 ASCII 5자 = 5바이트.
    assert_eq!(last.auto_typefix_bytes, Some(5));
}

/// 한글 약어: `주소..` 는 한글 2자 + `.` = 7바이트(글자 수 3). 한글·ASCII 가 섞인 글을 정확히 센다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wayland_counts_mixed_hangul_ascii_bytes() {
    let h = setup(11, "unim-wayland", |c| c.engine.default_category = InputCategory::Korean).await;
    h.note_frontend("Wayland").await;
    // 두벌식 "주소" = w n t h, 첫 '.' 이 조합을 확정하고 둘째 '.' 이 트리거를 완성한다.
    let frames = h.keys(&[W, N, T, H, PERIOD, PERIOD]).await;
    let last = &frames[5];
    assert_eq!(
        last.auto_typefix,
        Some((3, "서울".to_string(), String::new()))
    );
    assert_eq!(last.auto_typefix_bytes, Some(7));
    assert_eq!(last.commit, None);
}

/// 확장 직후 Shift+Backspace 로 되돌리면 `addr..` 로 돌아가고, 프레임은 같은 교체 채널이다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undo_returns_original_through_same_channel() {
    let h = setup(3, "gtk4-test", |_| {}).await;
    h.keys(&[A, D, D, R, PERIOD, PERIOD]).await;
    // 앱이 확장 뒤 문서를 알려 온다 — 커서 앞이 넣은 글과 같아야 되돌린다.
    h.surrounding("서울시 종로구 😀", 9).await;
    let undo = h.key_with(BACKSPACE, SHIFT_MASK).await;
    assert!(undo.consumed);
    // 넣었던 글(😀 포함 9자)을 지우고 원문 "addr.." 을 되돌린다.
    assert_eq!(
        undo.auto_typefix,
        Some((9, "addr..".to_string(), String::new()))
    );
    assert_eq!(undo.commit, None);
}

/// 되돌리기는 문서와 대조한다: 커서 앞 글이 넣은 글과 다르면(클릭으로 커서를 옮김) 거부하고
/// 키를 앱으로 보낸다. 대조할 문서가 없고 이모지가 든 글이면 역시 거부한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undo_refused_when_document_differs() {
    let h = setup(12, "gtk4-test", |_| {}).await;
    h.keys(&[A, D, D, R, PERIOD, PERIOD]).await;
    h.surrounding("다른 글 서울시", 8).await;
    let undo = h.key_with(BACKSPACE, SHIFT_MASK).await;
    assert!(!undo.consumed, "문서가 다르면 앱으로");
    assert!(undo.auto_typefix.is_none());

    let h = setup(13, "gtk4-test", |_| {}).await;
    h.keys(&[A, D, D, R, PERIOD, PERIOD]).await;
    let undo = h.key_with(BACKSPACE, SHIFT_MASK).await;
    assert!(!undo.consumed, "문서를 모르고 이모지가 든 글이면 앱으로");
}

/// 상용구가 오타 교정보다 우선: 등록 약어(`dkssud`)의 앞부분을 치는 동안은 교정하지 않는다.
/// 같은 키열이 상용구를 끄면 교정된다(대조).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn snippet_prefix_defers_auto_typefix() {
    let keys = [D, K, S, S, U, D];
    // 대조: 상용구를 끈 같은 키열은 오타 교정이 일어난다(첫 `.` 이 경계 키).
    let ctl = setup(4, "gtk4-test", |c| c.engine.snippet.enabled = false).await;
    let frames = ctl.keys(&[D, K, S, S, U, D, PERIOD]).await;
    assert!(
        frames.iter().any(|f| f.auto_typefix.is_some()),
        "대조군에서 오타 교정이 일어나야 시험이 의미 있다"
    );

    // 약어 `dkssud` 를 끝까지 쳐도(앞부분마다) 교정이 일어나지 않는다.
    let h = setup(5, "gtk4-test", |_| {}).await;
    let frames = h.keys(&keys).await;
    assert!(
        frames.iter().all(|f| f.auto_typefix.is_none()),
        "약어 앞부분에서는 오타 교정을 미룬다"
    );
}

/// 약어를 막 치고 트리거의 첫 글자(`.`)를 친 순간에도 오타 교정이 약어를 가로채지 않는다.
/// `.` 는 오타 교정의 단어 경계 키라, 코어 판정만으로는 `dkssud.` 에서 `안녕` 으로 교정된다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn partial_trigger_after_abbr_defers_auto_typefix() {
    let h = setup(13, "gtk4-test", |_| {}).await;
    let frames = h.keys(&[D, K, S, S, U, D, PERIOD, PERIOD]).await;
    assert!(frames[6].auto_typefix.is_none(), "첫 `.` 에서 교정하지 않는다");
    assert_eq!(frames[6].commit.as_deref(), Some("."));
    assert_eq!(
        frames[7].auto_typefix,
        Some((7, "안녕하세요".to_string(), String::new())),
        "둘째 `.` 에서 확장"
    );
}

/// `IBus` 호환 컨텍스트는 클라이언트가 surrounding 지원(`IBUS_CAP_SURROUNDING_TEXT`)을 알리기
/// 전에는 상용구가 켜지지 않는다(지우기 신호가 무시되면 약어가 남는다).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ibus_compat_context_is_not_expanded() {
    let h = setup(6, "ibus-test", |_| {}).await;
    let frames = h.keys(&[A, D, D, R, PERIOD, PERIOD]).await;
    let last = &frames[5];
    assert!(last.auto_typefix.is_none());
    assert_eq!(last.commit.as_deref(), Some("."), "트리거 글자가 그대로 확정");
}

/// 제외 앱(`app_id` 대소문자 무시 일치)에서는 확장하지 않는다. 다른 앱은 그대로.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn excluded_app_is_not_expanded() {
    let exclude = |c: &mut Config| c.engine.snippet.exclude_apps = vec!["Blocked-App".to_string()];
    let h = setup(7, "blocked-app:win1", exclude).await;
    let frames = h.keys(&[A, D, D, R, PERIOD, PERIOD]).await;
    assert!(frames[5].auto_typefix.is_none());

    let h = setup(8, "other-app:win1", exclude).await;
    let frames = h.keys(&[A, D, D, R, PERIOD, PERIOD]).await;
    assert!(frames[5].auto_typefix.is_some());
}

/// 설정에서 끄면(`enabled=false`) 확장하지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disabled_config_is_not_expanded() {
    let h = setup(9, "gtk4-test", |c| c.engine.snippet.enabled = false).await;
    let frames = h.keys(&[A, D, D, R, PERIOD, PERIOD]).await;
    assert!(frames[5].auto_typefix.is_none());
}

/// 상용구를 켜 둬도 약어와 무관한 오타 교정(`thro␣` → 소개)은 평소처럼 일어난다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unrelated_auto_typefix_still_applies() {
    let h = setup(10, "gtk4-test", |_| {}).await;
    let frames = h.keys(&[T, H, R, O, SPACE]).await;
    assert!(frames[4].auto_typefix.is_some(), "경계 교정이 일어나야 한다");
    assert_eq!(frames[4].mode_changed, Some(true));
}

/// `IBus` 호환 컨텍스트도 surrounding 지원을 알리면 확장한다 — 교체는 상용구 표식과 함께 나가
/// `IBus` 경로가 `DeleteSurroundingText` + `CommitText` 로 적용한다. 지원을 거두면 다시 끈다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ibus_compat_with_surrounding_cap_expands() {
    let h = setup(11, "ibus-test-11", |_| {}).await;
    h.tx.send(EngineRequest::SetIbusSurroundingCap { context_id: h.id, capable: true })
        .await
        .expect("SetIbusSurroundingCap");
    // IBus 컨텍스트는 FocusIn 에서 window id 가 `ibus-ctx-{id}` 로 바뀐다 — 능력은 이어져야 한다.
    let (ftx, frx) = tokio::sync::oneshot::channel();
    h.tx.send(EngineRequest::FocusIn {
        context_id: h.id,
        window_id: format!("ibus-ctx-{}", h.id),
        response: ftx,
    })
    .await
    .expect("FocusIn");
    let _ = frx.await;
    let frames = h.keys(&[SPACE, A, D, D, R, PERIOD, PERIOD]).await;
    let last = &frames[6];
    assert!(last.snippet_replace, "상용구 교체 표식");
    assert_eq!(last.auto_typefix.as_ref().map(|a| a.0), Some(5));
    assert_eq!(last.commit, None);

    h.tx.send(EngineRequest::SetIbusSurroundingCap { context_id: h.id, capable: false })
        .await
        .expect("SetIbusSurroundingCap");
    let frames = h.keys(&[SPACE, A, D, D, R, PERIOD, PERIOD]).await;
    assert!(!frames[6].snippet_replace);
    assert!(frames[6].auto_typefix.is_none());
}

/// 커서 앞 글을 알려 주지 않는 앱(터미널)에서 창을 옮겼다 돌아온 직후와 Reset(클릭) 직후의 첫 낱말도
/// 확장한다. 조합 중 Reset 도 클릭일 수 있어 같게 본다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn silent_app_expands_first_word_after_focus_and_reset() {
    const WIN: &str = "com.mitchellh.ghostty";
    let h = setup(14, WIN, |c| c.engine.default_category = InputCategory::Korean).await;
    let abbr = [W, N, T, H, PERIOD, PERIOD];
    let (r, rx) = oneshot::channel();
    h.tx.send(EngineRequest::FocusOut { context_id: h.id, response: r }).await.expect("FocusOut");
    rx.await.expect("FocusOut 응답");
    let (r, rx) = oneshot::channel();
    h.tx.send(EngineRequest::FocusIn { context_id: h.id, window_id: WIN.to_string(), response: r })
        .await
        .expect("FocusIn");
    rx.await.expect("FocusIn 응답");
    let expanded = |f: Vec<EngineResponse>| f[5].auto_typefix.as_ref().map(|a| a.0);
    assert_eq!(expanded(h.keys(&abbr).await), Some(3), "포커스 뒤");

    assert_eq!(h.reset().await, None);
    assert_eq!(expanded(h.keys(&abbr).await), Some(3), "Reset 뒤");

    h.keys(&[SPACE, W, N]).await;
    assert_eq!(h.reset().await.as_deref(), Some("주"));
    assert_eq!(expanded(h.keys(&abbr).await), Some(3), "조합 중 Reset 뒤");
}

/// 자동 오타 교정으로 고쳐진 낱말(`wnth` → `주소`)에 바로 트리거를 쳐도 확장한다. 커서 앞 글을
/// 알려 주지 않는 앱(터미널)에서도 같다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trigger_right_after_typefix_expands() {
    let h = setup(40, "gtk4-test", |_| {}).await;
    let frames = h.keys(&[W, N, T, H, PERIOD, PERIOD]).await;
    assert!(frames[3].auto_typefix.is_some(), "교정이 일어나야 시험이 의미 있다");
    assert_eq!(frames[5].auto_typefix, Some((3, "서울".to_string(), String::new())));
}
