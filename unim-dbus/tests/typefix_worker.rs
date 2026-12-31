//! 자동 오타 교정의 데몬 배선 시험 — 엔진 워커에 글쇠를 보내고, 프런트가 하는 대로 응답을 화면 글에 반영해 본다.

use std::sync::Once;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use tokio::time::sleep;
use unim::config::{Config, InputCategory};
use unim::keycode::KeyCode;
use unim_dbus::engine_worker::spawn_engine_worker;
use unim_dbus::service::{EngineRequest, EngineResponse};

const BACKSPACE: u32 = 14;
const SHIFT_MASK: u32 = 1;

static ENV: Once = Once::new();

/// 사용자 설정·사전·학습 기록이 섞이지 않게 빈 폴더를 쓴다.
fn init_env() {
    ENV.call_once(|| {
        let root = tempfile::tempdir().expect("tempdir").keep();
        // SAFETY: 워커를 띄우기 전에 프로세스에서 한 번만 부른다.
        unsafe { std::env::set_var("HOME", &root) };
        unsafe { std::env::set_var("XDG_CONFIG_HOME", root.join("config")) };
        unsafe { std::env::set_var("XDG_DATA_HOME", root.join("data")) };
        std::fs::create_dir_all(root.join("config").join("unim")).expect("config dir");
    });
}

/// 앱 하나: 확정된 글과 조합 중인 글.
struct App {
    tx: mpsc::Sender<EngineRequest>,
    text: String,
    preedit: String,
    mode: InputCategory,
}

impl App {
    async fn open(mode: InputCategory) -> Self {
        init_env();
        let mut config = Config::default();
        config.engine.default_category = mode;
        let (notify_tx, _) = mpsc::channel(16);
        let tx = spawn_engine_worker(config, notify_tx);
        let (r, rx) = oneshot::channel();
        tx.send(EngineRequest::CreateContext {
            id: 1,
            window_id: "gtk4-test".into(),
            response: r,
        })
        .await
        .expect("CreateContext");
        rx.await.expect("CreateContext 응답");
        let (r, rx) = oneshot::channel();
        tx.send(EngineRequest::FocusIn {
            context_id: 1,
            window_id: "gtk4-test".into(),
            response: r,
        })
        .await
        .expect("FocusIn");
        rx.await.expect("FocusIn 응답");
        Self {
            tx,
            text: String::new(),
            preedit: String::new(),
            mode,
        }
    }

    async fn key(&mut self, keycode: u32, state: u32) -> EngineResponse {
        let (r, rx) = oneshot::channel();
        self.tx
            .send(EngineRequest::ProcessKey {
                context_id: 1,
                keyval: 0,
                keycode,
                state,
                response: r,
            })
            .await
            .expect("ProcessKey");
        let resp = rx.await.expect("ProcessKey 응답");
        if let Some(c) = &resp.commit {
            self.text.push_str(c);
        }
        if let Some(p) = &resp.preedit {
            self.preedit.clone_from(p);
        }
        if let Some((delete, commit, preedit)) = &resp.auto_typefix {
            for _ in 0..*delete {
                self.text.pop();
            }
            self.text.push_str(commit);
            self.preedit.clone_from(preedit);
        }
        if !resp.consumed && keycode == BACKSPACE {
            self.text.pop();
        }
        if let Some(korean) = resp.mode_changed {
            self.mode = if korean {
                InputCategory::Korean
            } else {
                InputCategory::English
            };
        }
        resp
    }

    /// QWERTY 글자대로 글쇠를 친다.
    async fn type_keys(&mut self, keys: &str) -> &mut Self {
        for c in keys.chars() {
            let (code, shift) = (1..60u16)
                .flat_map(|code| [(code, false), (code, true)])
                .find(|&(code, shift)| {
                    KeyCode::from_evdev_keycode(code).to_char_for_layout("en_qwerty", shift) == Some(c)
                })
                .unwrap_or_else(|| panic!("QWERTY 에 없는 글자 {c:?}"));
            self.key(u32::from(code), if shift { SHIFT_MASK } else { 0 }).await;
        }
        self
    }

    /// 앱이 입력 상태를 비운다(앱 안을 클릭했을 때 등). 조합하던 글은 제자리에 확정된다.
    async fn reset(&mut self) {
        let (r, rx) = oneshot::channel();
        self.tx
            .send(EngineRequest::Reset {
                context_id: 1,
                response: r,
            })
            .await
            .expect("Reset");
        if let Some(commit) = rx.await.expect("Reset 응답") {
            self.text.push_str(&commit);
        }
        self.preedit.clear();
    }

    async fn hint(&mut self, kind: u32, keyval: u32) {
        self.tx
            .send(EngineRequest::SurroundingHint {
                context_id: 1,
                kind,
                keyval,
                state: 0,
            })
            .await
            .expect("SurroundingHint");
    }

    fn screen(&self) -> String {
        format!("{}{}", self.text, self.preedit)
    }
}

const KO: InputCategory = InputCategory::Korean;
const EN: InputCategory = InputCategory::English;
const BACKSPACE_SYM: u32 = 0xff08;
const LEFT_SYM: u32 = 0xff51;

/// 한글 상태로 친 영어를 되살릴 때 낱말 앞의 글은 그대로다. `process` 는 조합이 두 글자(`ㄷㄴ`)로 보일 때 고쳐진다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reverse_fix_deletes_only_the_word() {
    for (keys, screen) in [
        ("rm process", "그 process"),
        ("rm hello", "그 hello"),
        ("rm access", "그 access"),
    ] {
        let mut app = App::open(KO).await;
        app.type_keys(keys).await;
        assert_eq!(app.screen(), screen, "글쇠 {keys:?}");
    }
}

/// 앞서 치던 글쇠가 시간이 지나 버려진 뒤에도 앞의 글은 그대로다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reverse_fix_after_a_pause_deletes_only_the_word() {
    let mut app = App::open(KO).await;
    app.type_keys("ab").await;
    sleep(Duration::from_millis(5100)).await;
    app.type_keys("process").await;
    assert_eq!(app.screen(), "뮤process");
}

/// 낱말 중간에 다른 곳을 클릭하고 이어 치면 옮긴 자리의 글을 지우지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn click_ends_the_word() {
    for (mode, head, tail) in [(KO, "hel", "lo"), (EN, "dk", "ssu")] {
        // Reset 을 보내는 앱과 힌트만 보내는 앱
        for hint in [None, Some(2), Some(3), Some(8)] {
            let mut app = App::open(mode).await;
            app.type_keys(head).await;
            if let Some(kind) = hint {
                app.hint(kind, 0).await;
            } else {
                sleep(Duration::from_millis(450)).await;
                app.reset().await;
            }
            app.text = "옮긴 자리 ".into();
            app.type_keys(tail).await;
            assert!(app.text.starts_with("옮긴 자리 "), "{head}|{tail} {hint:?}: {}", app.screen());
        }
    }
}

/// GTK 모듈이 데몬에 보내지 않고 힌트로만 알리는 키(화살표, GTK4 의 Backspace)도 낱말을 끝낸다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keys_the_app_took_end_the_word() {
    let mut app = App::open(EN).await;
    app.type_keys("dk").await.hint(1, LEFT_SYM).await;
    app.text = "옮긴 자리 ".into();
    app.type_keys("ssu").await;
    assert!(app.text.starts_with("옮긴 자리 "), "{}", app.screen());

    let mut app = App::open(EN).await;
    app.type_keys("ok eog").await.hint(1, BACKSPACE_SYM).await;
    app.text.pop();
    app.type_keys("gksalsrnr").await;
    assert!(app.text.starts_with("ok "), "{}", app.screen());
}

/// 키를 받은 직후 앱이 스스로 보낸 Reset(XIM 등)은 치던 낱말을 끊지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reset_right_after_a_key_keeps_the_word() {
    let mut app = App::open(EN).await;
    app.type_keys("dk").await.reset().await;
    app.type_keys("ssu").await;
    assert_eq!(app.screen(), "안녀");
}
