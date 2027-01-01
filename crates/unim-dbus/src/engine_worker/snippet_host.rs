//! 상용구 색인 공유와 호스트별 지원 판정

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use unim::config::Config;
use unim::input_engine::InputEngine;
use unim::input_engine::SnippetReplacement;
use unim::snippet::{SnippetIndex, SnippetStore};
use unim::unim_log;
use super::host_emits_hanja_replacement;
use super::word_gate::extract_app_id;

/// 데몬 전체가 공유하는 상용구 색인. 워커가 `snippets.toml` 을 (재)읽을 때 갱신하고,
/// 엔진 생성 지점([`new_daemon_engine`])이 읽어 간다. 엔진이 FocusOut·Reset·재구성으로
/// 재생성돼도 색인을 따로 들고 다닐 필요가 없다.
static SNIPPET_INDEX: Mutex<Option<Arc<SnippetIndex>>> = Mutex::new(None);

fn shared_snippet_index() -> Arc<SnippetIndex> {
    SNIPPET_INDEX
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_default()
}

/// 상용구 파일을 (재)읽은 뒤 공유 색인을 바꾸고 살아 있는 모든 엔진에 밀어 넣는다.
pub(super) fn publish_snippet_index(store: &SnippetStore, contexts: &mut HashMap<u32, InputEngine>) {
    let index = Arc::new(store.index());
    if let Ok(mut g) = SNIPPET_INDEX.lock() {
        *g = Some(Arc::clone(&index));
    }
    for engine in contexts.values_mut() {
        engine.set_snippet_index(Arc::clone(&index));
    }
}

/// 이 컨텍스트에서 상용구 교체·등록 창을 실행할 수 있는가. 교체 페이로드를 소비하는 프런트
/// (`AutoTypefixApply` 채널)와 같은 기준이다 — `IBus` 호환 컨텍스트는 페이로드를 버려 문서가
/// 어긋나므로 끈다.
fn host_supports_snippet(window_id: &str) -> bool {
    if window_id.starts_with("ibus-") {
        // IBus 호환: 교체를 `DeleteSurroundingText` + `CommitText` 로 보낸다
        // (`ibus_compat::ibus_context::emit_engine_response`). 클라이언트가 surrounding 을
        // 지원한다고 알린 컨텍스트만 — GTK im-ibus 는 앱이 surrounding 을 못 주면 이 비트를 끈다.
        let Some(id) = ibus_window_context_id(window_id) else {
            return false;
        };
        return IBUS_SURROUNDING_CONTEXTS
            .lock()
            .is_ok_and(|s| s.contains(&id));
    }
    host_emits_hanja_replacement(window_id)
}

/// `IBus` window id 끝의 컨텍스트 id. 생성 때는 `ibus-{client}-{id}`·`ibus-portal-{client}-{id}`,
/// `FocusIn` 뒤에는 `ibus-ctx-{id}` 로 바뀌므로 window id 문자열 대신 이 id 로 찾는다.
fn ibus_window_context_id(window_id: &str) -> Option<u32> {
    window_id.rsplit('-').next()?.parse().ok()
}

/// `IBUS_CAP_SURROUNDING_TEXT` 를 알린 `IBus` 호환 컨텍스트 id.
static IBUS_SURROUNDING_CONTEXTS: Mutex<std::collections::BTreeSet<u32>> =
    Mutex::new(std::collections::BTreeSet::new());

pub(super) fn set_ibus_surrounding_context(context_id: u32, capable: bool) {
    if let Ok(mut s) = IBUS_SURROUNDING_CONTEXTS.lock() {
        if capable {
            s.insert(context_id);
        } else {
            s.remove(&context_id);
        }
    }
}

/// 엔진에 상용구 호스트 설정을 건다: 트리거·단축키(config), 색인(공유), 처리 능력(프런트),
/// 켜기(`enabled` + 능력 + 제외 앱). 앱 판정은 word 게이트와 같은 `extract_app_id(window_id)`.
/// 엔진 생성·설정 리로드·FocusIn(앱 전환)에서 부른다. 이미 같은 상태면 꼬리를 건드리지 않는다.
pub(super) fn apply_snippet_host(engine: &mut InputEngine, config: &Config, window_id: &str) {
    let sc = &config.engine.snippet;
    let capable = host_supports_snippet(window_id);
    engine.set_snippet_config(config);
    engine.set_snippet_index(shared_snippet_index());
    engine.set_snippet_replace_capable(capable);
    engine.set_snippet_register_capable(capable);
    engine.set_snippet_trust_silent_app(true);
    let enabled = sc.enabled && capable && !sc.is_app_excluded(extract_app_id(window_id));
    if engine.snippet_enabled() != enabled {
        engine.set_snippet_enabled(enabled);
    }
}

/// 이 컨텍스트가 순수 Wayland 프런트인가(`NoteFrontend` 이름, 모르면 `window_id` 상수).
pub(super) fn is_wayland_context(
    context_frontends: &HashMap<u32, String>,
    context_windows: &HashMap<u32, String>,
    context_id: u32,
) -> bool {
    context_frontends
        .get(&context_id)
        .is_some_and(|f| f == "Wayland")
        || context_windows
            .get(&context_id)
            .is_some_and(|w| w == "unim-wayland")
}

/// 상용구 교체 프레임을 응답 형식으로 바꾼다. 한자 단어 교체(대상①)와 같은 교체 채널
/// `(delete_chars, insert, "")` 이고, 호출부가 `fix_has_replay=false` 로 두면 이 프레임의
/// 확정·preedit 이 억제된다. `exact_bytes` 는 Wayland 프런트가 바이트 수를 추정하지 않도록
/// `delete_text` 의 UTF-8 길이를 따로 싣는다(Wayland 컨텍스트일 때만 Some).
pub(super) fn snippet_frame(r: &SnippetReplacement, wayland: bool) -> ((u32, String, String), Option<u32>) {
    (
        (r.delete_chars, r.insert.clone(), String::new()),
        wayland.then_some(u32::try_from(r.delete_text.len()).unwrap_or(u32::MAX)),
    )
}

/// 등록 창(`unim-settings --snippet-add`)을 띄운다. 선택 글은 표준 입력으로만 넘기고
/// (프로세스 목록 노출 방지) 기다리지 않는다. 쓰기·회수는 별도 스레드가 맡는다.
pub(super) fn spawn_snippet_register(selection: String) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    // 단축키를 누르고 있으면 자동 반복마다 신호가 온다 — 등록 창은 단일 인스턴스 잠금을 건너뛰므로
    // 1.5초 안의 재요청은 버린다(TSF `register::launch_snippet_register` 와 같은 간격).
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    if let Ok(mut last) = LAST.lock() {
        let now = Instant::now();
        if last.is_some_and(|t| now.duration_since(t) < Duration::from_millis(1500)) {
            return;
        }
        *last = Some(now);
    }
    let program = installed_program("unim-settings");
    let chars = selection.chars().count();
    thread::spawn(move || {
        let child = Command::new(&program)
            .arg("--snippet-add")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match child {
            Ok(mut child) => {
                if let Some(mut stdin) = child.stdin.take() {
                    // 선택이 없으면 빈 입력. 받는 쪽이 닫혀 있어도 무시한다.
                    let _ = stdin.write_all(selection.as_bytes());
                }
                // 창이 닫힐 때까지 기다려 좀비를 남기지 않는다(워커와 별개 스레드).
                let _ = child.wait();
            }
            Err(e) => unim_log!("ENGINE_WORKER", "[snippet] 등록 창 실행 실패: {}", e),
        }
    });
    unim_log!("ENGINE_WORKER", "[snippet] 등록 창 실행: 선택 {}자", chars);
}

/// 프로그램을 띄우고 기다리지 않는다. 좀비를 남기지 않게 별도 스레드가 끝을 거둔다.
pub(super) fn spawn_program(name: &'static str, args: &'static [&'static str]) {
    use std::process::{Command, Stdio};
    thread::spawn(move || {
        let child = Command::new(installed_program(name))
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match child {
            Ok(mut child) => {
                let _ = child.wait();
            }
            Err(e) => unim_log!("ENGINE_WORKER", "[Engine Worker] {} 실행 실패: {}", name, e),
        }
    });
}

/// UNIM 프로그램의 실행 파일: 데몬과 짝인 설치 위치(`$PREFIX/libexec/unim-daemon` ↔
/// `$PREFIX/bin/unim-settings`, 개발 빌드는 같은 폴더)를 먼저 보고, 없으면 PATH.
fn installed_program(name: &str) -> std::path::PathBuf {
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(std::path::Path::to_path_buf)) {
        let mut cands = vec![dir.join(name)];
        if let Some(prefix) = dir.parent() {
            cands.push(prefix.join("bin").join(name));
        }
        if let Some(found) = cands.into_iter().find(|p| p.is_file()) {
            return found;
        }
    }
    std::path::PathBuf::from("unim-settings")
}
