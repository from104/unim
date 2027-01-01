//! 시스템 트레이 (`StatusNotifierItem`)
//!
//! ksni 기반 트레이 아이콘 구현.
//! 툴킷에 무관한 코드로, 향후 `unim-gui-common`으로 추출될 대상입니다.

use std::sync::mpsc::Sender;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

use tokio::sync::mpsc::Sender as TokioSender;

use ksni::blocking::TrayMethods;
use ksni::menu::{RadioGroup, RadioItem, StandardItem, SubMenu};
use rust_i18n::t;
use unim::quick_menu::{QuickItem, QuickKind, QuickMenu, QuickMenuSource, QuickSection};
use unim::status::InputCategory;
use unim::unim_log;

use crate::types::{GuiAction, IndicatorState, SETTINGS_TX};

/// ksni 트레이 라이프사이클 컨트롤러.
///
/// `Arc<TrayController>`로 공유해 dbus watcher 태스크에서 start/stop 호출 가능.
/// gnome-shell 이 활성 프런트엔드에 등록되면 트레이를 숨기고,
/// 해제되면 다시 띄운다 (shutdown→respawn 패턴).
pub struct TrayController {
    state: Arc<RwLock<IndicatorState>>,
    popup_tx: Sender<GuiAction>,
    dbus_action_tx: TokioSender<GuiAction>,
    /// ksni handle 보관. None = 트레이 꺼진 상태.
    handle: Mutex<Option<ksni::blocking::Handle<UnimTray>>>,
    /// gnome-shell 확장이 대신 표시해서 트레이를 일부러 내린 상태.
    /// 이때는 [`Self::ensure_registered`] 가 트레이를 되살리지 않는다.
    suppressed: AtomicBool,
    /// 패널(StatusNotifierWatcher)에 등록되지 못한 채 떠 있는 상태.
    /// ksni 의 `watcher_offline`/`watcher_online` 이 켜고 끈다.
    offline: Arc<AtomicBool>,
    /// 자판·음성 모델 빠른 선택 목록. [`Self::run_update_loop`] 이 새로 읽는다.
    quick: Arc<RwLock<QuickMenu>>,
}

/// 빠른 선택 목록이 바뀌었는지 보는 간격. 메뉴를 열 때 알려 주지 않는 패널이 있어(ksni 도 넘겨주지
/// 않는다) 미리 읽어 둔다. 바뀐 것이 없으면 파일 시각만 본다.
const QUICK_MENU_INTERVAL: Duration = Duration::from_secs(2);

impl TrayController {
    pub fn new(
        state: Arc<RwLock<IndicatorState>>,
        popup_tx: Sender<GuiAction>,
        dbus_action_tx: TokioSender<GuiAction>,
    ) -> Self {
        Self {
            state,
            popup_tx,
            dbus_action_tx,
            handle: Mutex::new(None),
            suppressed: AtomicBool::new(false),
            offline: Arc::new(AtomicBool::new(false)),
            quick: Arc::default(),
        }
    }

    /// 트레이를 띄운다. 이미 떠 있거나 gnome-shell 때문에 내린 상태면 no-op.
    ///
    /// ksni 의 blocking API 는 이 크레이트에서 `async-io` 백엔드로 돌므로 tokio 안에서
    /// 불러도 panic 하지 않는다. 다만 D-Bus 왕복을 기다리며 **막으므로**, async 코드에서는
    /// [`Self::start_async`] 처럼 블로킹 스레드로 넘겨 부른다.
    pub fn start(&self) {
        let mut guard = self.lock_handle();
        self.start_locked(&mut guard);
    }

    /// 트레이를 종료한다. 이미 꺼져 있으면 no-op. 막는 호출이다 — [`Self::start`] 참고.
    pub fn stop(&self) {
        let mut guard = self.lock_handle();
        Self::stop_locked(&mut guard);
    }

    /// `handle` 잠금을 쥔 채로 띄운다. 숨김 여부도 잠금 안에서 다시 본다 —
    /// 그래야 [`Self::ensure_registered`] 와 [`Self::spawn_stop`] 이 엇갈려도
    /// 내린 트레이가 되살아나지 않는다.
    fn start_locked(&self, guard: &mut Option<ksni::blocking::Handle<UnimTray>>) {
        if guard.is_some() || self.suppressed.load(Ordering::SeqCst) {
            return;
        }
        let tray = UnimTray {
            state: self.state.clone(),
            popup_tx: self.popup_tx.clone(),
            dbus_action_tx: self.dbus_action_tx.clone(),
            offline: self.offline.clone(),
            quick: self.quick.clone(),
        };
        self.offline.store(false, Ordering::SeqCst);
        // 패널(StatusNotifierWatcher)보다 먼저 떠도 포기하지 않는다. 기본값(false)이면
        // 로그인 때 autostart 가 패널보다 빠를 때 `ServiceUnknown` 으로 spawn 이 실패하고
        // 다시 시도하지 않아 트레이가 끝까지 안 보였다(Xfce·KDE·sway 재현). true 면 그
        // 오류를 `watcher_offline` 으로 돌리고, 패널이 뜨면 ksni 가 스스로 등록한다.
        match tray.assume_sni_available(true).spawn() {
            Ok(h) => {
                unim_log!("INDICATOR", "[TrayController] 트레이 시작됨");
                *guard = Some(h);
            }
            Err(e) => {
                unim_log!("INDICATOR", "[TrayController] 트레이 시작 실패: {}", e);
            }
        }
    }

    /// `handle` 잠금. 앞선 호출이 패닉해 잠금이 오염됐어도 트레이를 영영 잃지 않도록
    /// 기록만 남기고 안의 값을 그대로 쓴다(`Option<Handle>` 은 어느 시점에 끊겨도 온전하다).
    fn lock_handle(&self) -> std::sync::MutexGuard<'_, Option<ksni::blocking::Handle<UnimTray>>> {
        self.handle.lock().unwrap_or_else(|e| {
            unim_log!("INDICATOR", "[TrayController] 잠금 오염 복구(앞선 호출 패닉)");
            // 한 번 복구했으면 오염 표시를 지워 다음 호출부터는 평소대로 잠근다.
            self.handle.clear_poison();
            e.into_inner()
        })
    }

    /// 숨김 요청용 stop: 잠금을 쥔 **뒤에** 숨김 상태를 다시 본다. 그 사이 다른 요청이
    /// 트레이를 다시 보이라고 했다면(`suppressed == false`) 늦게 도착한 이 stop 은 버린다.
    fn stop_if_suppressed(&self) {
        let mut guard = self.lock_handle();
        if self.suppressed.load(Ordering::SeqCst) {
            Self::stop_locked(&mut guard);
        }
    }

    fn stop_locked(guard: &mut Option<ksni::blocking::Handle<UnimTray>>) {
        if let Some(h) = guard.take() {
            // 옛 연결이 실제로 닫힐 때까지 기다린다. 기다리지 않으면 곧이은 start() 의
            // 새 항목과 잠깐 겹쳐 아이콘이 둘 보이거나 깜빡일 수 있다.
            h.shutdown().wait();
            unim_log!("INDICATOR", "[TrayController] 트레이 종료됨");
        }
    }

    /// 트레이를 보이라는 요청(gnome-shell 이 빠졌을 때 등). 숨김 상태를 풀고 띄운다.
    /// 막는 호출이다 — 동기 코드용. async 코드에서는 [`Self::start_async`].
    pub fn spawn_start(self: &Arc<Self>) {
        self.suppressed.store(false, Ordering::SeqCst);
        let me = self.clone();
        let _ = thread::spawn(move || me.start()).join();
    }

    /// 트레이를 내리라는 요청(gnome-shell 확장이 대신 표시할 때). 숨김 상태로 두므로
    /// [`Self::ensure_registered`] 도 되살리지 않는다. 동기 코드용 — async 는 [`Self::stop_async`].
    pub fn spawn_stop(self: &Arc<Self>) {
        self.suppressed.store(true, Ordering::SeqCst);
        let me = self.clone();
        let _ = thread::spawn(move || me.stop_if_suppressed()).join();
    }

    /// [`Self::spawn_start`] 의 async 판. 막는 일은 tokio 블로킹 스레드에서 해서,
    /// 느린 패널을 기다리는 동안에도 같은 런타임의 D-Bus 감시(모드·팝업 시그널)가 멈추지 않는다.
    pub async fn start_async(self: &Arc<Self>) {
        self.suppressed.store(false, Ordering::SeqCst);
        let me = self.clone();
        log_join(tokio::task::spawn_blocking(move || me.start()).await);
    }

    /// [`Self::spawn_stop`] 의 async 판.
    pub async fn stop_async(self: &Arc<Self>) {
        self.suppressed.store(true, Ordering::SeqCst);
        let me = self.clone();
        log_join(tokio::task::spawn_blocking(move || me.stop_if_suppressed()).await);
    }

    /// 패널(StatusNotifierWatcher)이 떠 있는데 트레이가 거기 등록돼 있지 않으면
    /// 트레이를 새로 띄운다. 등록돼 있거나 일부러 내린 상태면 아무것도 안 한다.
    ///
    /// ksni 는 첫 등록이 `ServiceUnknown` 으로 실패한 뒤에야 패널 등장 시그널을
    /// 구독하므로, 그 사이에 패널이 뜨면 시그널을 놓치고 다시 시도하지 않는다.
    /// `ServiceUnknown` 이 아닌 오류로 spawn 이 실패해도 마찬가지다.
    /// 그런 경우를 `dbus_client::watch_sni_watcher` 가 이 메서드로 메운다.
    ///
    /// 내리고 다시 띄우는 일 전체를 `handle` 잠금 하나 안에서 해서, 그 사이에
    /// `spawn_stop` 이 끼어들어도 그 stop 은 이 일이 끝난 뒤에 돈다.
    ///
    /// 알려진 한계: 등록 오류 뒤 패널 이름의 주인이 바로 바뀌면(옛 주인 → 새 주인)
    /// ksni 0.3.5 는 다시 등록하면서도 `watcher_online` 을 부르지 않아 `offline` 이 남고,
    /// 그러면 여기서 멀쩡한 트레이를 한 번 더 띄운다. 깜빡임 한 번으로 끝난다.
    pub fn ensure_registered(&self) {
        let mut guard = self.lock_handle();
        if self.suppressed.load(Ordering::SeqCst) {
            return;
        }
        if guard.is_some() && !self.offline.load(Ordering::SeqCst) {
            return;
        }
        unim_log!(
            "INDICATOR",
            "[TrayController] 패널이 떠 있는데 트레이가 등록되지 않음 → 다시 띄움"
        );
        Self::stop_locked(&mut guard);
        self.start_locked(&mut guard);
    }

    /// [`Self::ensure_registered`] 의 async 판. 기다리는 쪽이 취소돼도 이미 넘긴 블로킹
    /// 작업은 끝까지 돈다(숨김 상태는 잠금 안에서 다시 보므로 숨긴 트레이를 되살리지는 않는다).
    pub async fn ensure_registered_async(self: &Arc<Self>) {
        let me = self.clone();
        log_join(tokio::task::spawn_blocking(move || me.ensure_registered()).await);
    }

    pub fn is_running(&self) -> bool {
        self.lock_handle().is_some()
    }

    /// 트레이 아이콘 업데이트 요청.
    pub fn update(&self) {
        {
            let guard = self.lock_handle();
            if let Some(h) = guard.as_ref() {
                h.update(|_| {});
            }
        }
    }

    /// 빠른 선택 목록을 새로 읽는다. 바뀌었으면 `true`.
    fn refresh_quick(&self, source: &mut QuickMenuSource) -> bool {
        let mut menu = source.load();
        // 모델 파일만 있고 음성 꾸러미가 없으면 골라도 쓸 데가 없다.
        if crate::voice_devices::voice_exe_path().is_none() {
            menu.voice_model = QuickSection::default();
        }
        let mut quick = self.quick.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        let changed = *quick != menu;
        *quick = menu;
        changed
    }

    /// 별도 스레드에서 트레이 업데이트 루프 실행.
    ///
    /// `update_rx`: `()` 수신 시 트레이 아이콘 갱신.
    /// 컨트롤러 소유권은 Arc로 공유되어 있어야 한다.
    pub fn run_update_loop(
        controller: Arc<TrayController>,
        update_rx: std::sync::mpsc::Receiver<()>,
    ) {
        thread::spawn(move || {
            let mut source = QuickMenuSource::new(crate::help::ui_language_is_korean());
            loop {
                // GNOME 확장이 대신 보이는 동안에는 읽을 까닭이 없다.
                let changed = !controller.suppressed.load(Ordering::SeqCst) && controller.refresh_quick(&mut source);
                if changed {
                    controller.update();
                }
                match update_rx.recv_timeout(QUICK_MENU_INTERVAL) {
                    Ok(()) => {
                        controller.update();
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });
    }
}

/// 블로킹 스레드에서 돈 트레이 작업이 패닉했으면 기록한다(조용히 묻히지 않게).
fn log_join(r: Result<(), tokio::task::JoinError>) {
    if let Err(e) = r {
        unim_log!("INDICATOR", "[TrayController] 트레이 작업 실패: {}", e);
    }
}

/// ksni 트레이 구현
#[derive(Debug)]
pub struct UnimTray {
    pub state: Arc<RwLock<IndicatorState>>,
    pub popup_tx: Sender<GuiAction>,
    /// 트레이 → `DBus` watcher: `SetGlobalMode` 전달 채널 (tokio mpsc)
    pub dbus_action_tx: TokioSender<GuiAction>,
    /// 패널에 등록되지 못한 상태 — [`TrayController`] 와 공유.
    pub offline: Arc<AtomicBool>,
    /// 빠른 선택 목록 — [`TrayController`] 와 공유.
    pub quick: Arc<RwLock<QuickMenu>>,
}

/// 메뉴 이름의 `_` 는 단축 글자 표시로 읽히므로 겹쳐 적는다.
fn menu_text(s: &str) -> String {
    s.replace('_', "__")
}

/// 빠른 선택 항목들을 라디오 묶음으로.
fn quick_radio(kind: QuickKind, items: &[QuickItem], current: &str) -> ksni::MenuItem<UnimTray> {
    let ids: Vec<String> = items.iter().map(|i| i.id.clone()).collect();
    RadioGroup {
        // 이 묶음에 지금 쓰는 항목이 없으면 아무것도 고르지 않은 채로 둔다.
        selected: ids.iter().position(|id| id == current).unwrap_or(usize::MAX),
        select: Box::new(move |this: &mut UnimTray, index| {
            if let Some(id) = ids.get(index)
                && let Err(e) = this.dbus_action_tx.try_send(GuiAction::SetQuickChoice(kind, id.clone())) {
                    unim_log!("INDICATOR", "{} 바꾸기 요청 전달 실패: {}", kind.config_key(), e);
                }
        }),
        options: items.iter().map(|i| RadioItem { label: menu_text(&i.label), ..Default::default() }).collect(),
    }
    .into()
}

impl UnimTray {
    /// 자판·음성 모델 하위 메뉴. 한글 자판은 분류마다 한 단계 더 들어간다.
    fn quick_items(&self) -> Vec<ksni::MenuItem<Self>> {
        let quick = self.quick.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        QuickKind::ALL
            .into_iter()
            .map(|kind| (kind, quick.section(kind)))
            .filter(|(_, s)| !s.items.is_empty())
            .map(|(kind, s)| {
                let submenu = s.groups().into_iter().map(|(group, items)| {
                    let radio = quick_radio(kind, items, &s.current);
                    if group.is_empty() {
                        return radio;
                    }
                    SubMenu { label: menu_text(group), submenu: vec![radio], ..Default::default() }.into()
                });
                SubMenu { label: menu_text(&s.heading()), submenu: submenu.collect(), ..Default::default() }.into()
            })
            .collect()
    }

    fn request_mode(&self, korean: bool) {
        if let Err(e) = self.dbus_action_tx.try_send(GuiAction::SetGlobalMode(korean)) {
            // 데몬이 다시 뜨는 중이거나 요청이 밀렸다. 모드는 바뀌지 않았고, 메뉴는
            // 다음 GlobalModeChanged 에서 실제 상태로 다시 그려진다.
            unim_log!("INDICATOR", "모드 전환 요청 전달 실패(korean={}): {}", korean, e);
        }
    }
}

impl ksni::Tray for UnimTray {
    fn id(&self) -> String {
        "unim-indicator".into()
    }

    /// 아이콘 테마 **루트**(그 아래에 `hicolor/…`)를 알린다. 설치 접두사가 패널의
    /// 기본 검색 경로(`XDG_DATA_DIRS`)에 없을 때(예: `/opt`)를 위한 것이다.
    /// 빌드에 `UNIM_DATADIR` 가 없으면 비워 두고 패널의 기본 검색에 맡긴다.
    fn icon_theme_path(&self) -> String {
        option_env!("UNIM_DATADIR")
            .map(|d| d.trim_end_matches('/'))
            .filter(|d| !d.is_empty())
            .map(|d| format!("{d}/icons")).unwrap_or_default()
    }

    fn watcher_online(&self) {
        self.offline.store(false, Ordering::SeqCst);
        unim_log!("INDICATOR", "[TrayController] 패널 등장 → 트레이 등록");
    }

    fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
        self.offline.store(true, Ordering::SeqCst);
        unim_log!("INDICATOR", "[TrayController] 패널 없음, 기다림: {:?}", reason);
        // true = 트레이 서비스를 살려 두고 패널이 뜨길 기다린다.
        true
    }

    fn icon_name(&self) -> String {
        let category = self
            .state
            .read()
            .map_or(InputCategory::English, |s| s.category);
        // `-symbolic` 판을 쓴다: Xfce 처럼 symbolic 을 아는 GTK 패널은 이름의 `-symbolic` 을
        // 보고 테마 글자색으로 다시 칠하고, KDE 는 SVG 안의 `ColorScheme-Text` 스타일로 칠한다.
        // 둘 다 안 하는 패널(waybar 등)에서는 SVG 기본값인 밝은 흰색으로 보인다.
        // 흰색 고정인 `unim-korean.svg` 는 GNOME 확장 전용으로 둔다.
        match category {
            InputCategory::Korean => "unim-korean-symbolic".into(),
            InputCategory::English => "unim-english-symbolic".into(),
        }
    }

    fn title(&self) -> String {
        let category = self
            .state
            .read()
            .map_or(InputCategory::English, |s| s.category);
        match category {
            InputCategory::Korean => t!("tray_title_korean").into(),
            InputCategory::English => t!("tray_title_english").into(),
        }
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        let category = self
            .state
            .read()
            .map_or(InputCategory::English, |s| s.category);

        let mode_desc = match category {
            InputCategory::Korean => t!("tray_tooltip_korean_mode"),
            InputCategory::English => t!("tray_tooltip_english_mode"),
        };

        ksni::ToolTip {
            title: t!("tray_tooltip_title").into(),
            description: mode_desc.into(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        // 좌클릭 = 한/영 토글: 현재 모드의 반대값을 엔진에 전달
        let current = self
            .state
            .read()
            .map_or(InputCategory::English, |s| s.category);
        let next_korean = match current {
            InputCategory::Korean => false,
            InputCategory::English => true,
        };
        unim_log!("INDICATOR", "트레이 좌클릭 → 모드 토글: korean={}", next_korean);
        self.request_mode(next_korean);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        let current_category = self
            .state
            .read()
            .map_or(InputCategory::English, |s| s.category);
        let mut items = vec![
            // 한/영은 라디오 묶음으로 낸다. 예전처럼 라벨 앞에 "✓ "·공백을 붙여 맞추면
            // 비례 글꼴에서 줄이 어긋나고(KDE 실측) 화면 읽기 프로그램도 선택 상태를 모른다.
            RadioGroup {
                selected: match current_category {
                    InputCategory::Korean => 0,
                    InputCategory::English => 1,
                },
                select: Box::new(|this: &mut Self, index| {
                    // 순서는 아래 options 와 같다: 0 = 한국어, 1 = 영어.
                    let korean = match index {
                        0 => true,
                        1 => false,
                        other => {
                            unim_log!("INDICATOR", "메뉴 → 알 수 없는 모드 항목: {}", other);
                            return;
                        }
                    };
                    unim_log!("INDICATOR", "메뉴 → 모드 전환 요청: korean={}", korean);
                    this.request_mode(korean);
                }),
                options: vec![
                    RadioItem {
                        label: t!("tray_menu_korean").into(),
                        ..Default::default()
                    },
                    RadioItem {
                        label: t!("tray_menu_english").into(),
                        ..Default::default()
                    },
                ],
            }
            .into(),
            ksni::MenuItem::Separator,
        ];
        let quick = self.quick_items();
        if !quick.is_empty() {
            items.extend(quick);
            items.push(ksni::MenuItem::Separator);
        }
        items.push(
            StandardItem {
                label: t!("tray_menu_settings").into(),
                icon_name: "preferences-system".into(),
                activate: Box::new(|_: &mut Self| {
                    open_settings();
                }),
                ..Default::default()
            }
            .into(),
        );
        if let Some(program) = screen_keyboard_program() {
            items.push(
                StandardItem {
                    label: t!("tray_menu_screen_keyboard").into(),
                    icon_name: "input-keyboard".into(),
                    activate: Box::new(move |_: &mut Self| toggle_screen_keyboard(&program)),
                    ..Default::default()
                }
                .into(),
            );
        }
        items.extend([
            StandardItem {
                label: t!("tray_menu_help").into(),
                icon_name: "help-browser".into(),
                activate: Box::new(|_: &mut Self| {
                    open_help();
                }),
                ..Default::default()
            }
            .into(),
            ksni::MenuItem::Separator,
            StandardItem {
                label: t!("tray_menu_restart").into(),
                icon_name: "view-refresh".into(),
                activate: Box::new(|_: &mut Self| request_restart()),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: t!("tray_menu_quit").into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|_: &mut Self| {
                    unim_log!("INDICATOR", "인디케이터 종료");
                    std::process::exit(0);
                }),
                ..Default::default()
            }
            .into(),
        ]);
        items
    }
}

/// 내장 설정 다이얼로그를 GTK 이벤트 루프에 `GuiAction`으로 요청
fn open_settings() {
    if let Ok(tx) = SETTINGS_TX.lock()
        && let Some(tx) = tx.as_ref() {
            let _ = tx.send(GuiAction::OpenSettings);
        }
}

/// 다시 시작을 호스트 이벤트 루프에 요청(확인 창을 띄워야 해서 여기서 하지 않는다).
fn request_restart() {
    unim_log!("INDICATOR", "메뉴 → 다시 시작 요청");
    if let Ok(tx) = SETTINGS_TX.lock()
        && let Some(tx) = tx.as_ref() {
            let _ = tx.send(GuiAction::Restart);
        }
}

/// 화면 키보드 실행 파일. 따로 설치하는 꾸러미라 없으면 메뉴에 내지 않는다.
fn screen_keyboard_program() -> Option<std::path::PathBuf> {
    let beside = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.to_path_buf()));
    let path = std::env::var_os("PATH").unwrap_or_default();
    beside
        .into_iter()
        .chain(std::env::split_paths(&path))
        .map(|dir| dir.join("unim-osk"))
        .find(|p| p.is_file())
}

/// 화면 키보드를 보이거나 숨긴다. 떠 있는 창을 찾는 일은 `unim-osk` 가 한다.
fn toggle_screen_keyboard(program: &std::path::Path) {
    match std::process::Command::new(program).arg("--toggle").spawn() {
        // 끝난 프로세스를 거두는 일만 한다.
        Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
        Err(e) => unim_log!("INDICATOR", "화면 키보드 실행 실패: {}", e),
    }
}

/// 오프라인 매뉴얼 열기를 호스트 이벤트 루프에 `GuiAction`으로 요청.
///
/// 이 크레이트는 툴킷 무관이라 여기서 직접 열지 않는다 — `open_settings` 와 동일한
/// 채널을 타며, 실제 `xdg-open` 은 `unim-indicator` 의 GTK 루프가 수행한다.
fn open_help() {
    unim_log!("INDICATOR", "메뉴 → 도움말 열기 요청");
    if let Ok(tx) = SETTINGS_TX.lock()
        && let Some(tx) = tx.as_ref() {
            let _ = tx.send(GuiAction::OpenHelp);
        }
}
