//! 음성 인식 모델 파일 구역 — 설정 > 음성 입력 > "인식 모델" 행 바로 아래.
//!
//! 카탈로그의 모델마다 한 행(상태·진행·버튼)을 두고, 모델이 하나도 없으면 권장 모델 안내 배너를 띄운다.
//! 받기는 `unim-voice --download-model` 자식 프로세스([`DownloadJob`])가 하며, **동의 대화상자에서
//! [받기]를 눌러야만** 시작한다. 진행 사건은 mpsc 채널로 받아 `glib::timeout_add_local` 타이머가
//! 메인 스레드에서 행에 반영한다(페이지를 다시 짓지 않아 사용자 위치·초점이 유지된다).
//!
//! 순수 로직(상태 → 문구·버튼, 오류 코드 → 문구 키)은 [`compute_view`]·[`error_key`] 등에 모아 단위 시험한다.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::time::Duration;

use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use rust_i18n::t;

use unim::config::VoiceBackend;
use unim::voice_models::{self as vm, CatalogEntry, InstallState, CATALOG};
use unim_gui_common::voice_devices::{probe_full_async, DeviceProbe, GpuProbe};
use unim_gui_common::voice_model_download::{
    format_size, is_busy, percent, remove_model, DlErrorCode, DlEvent, DownloadJob,
};

// ─────────────────────────────────────────────────────────────
// 순수 로직 (시험 대상)
// ─────────────────────────────────────────────────────────────

/// 행의 일시 상태 — 받는 중·오류처럼 파일 시스템에서 알 수 없는 것.
#[derive(Debug, Clone, PartialEq, Eq)]
enum RowState {
    Idle,
    Downloading { done: u64, total: u64 },
    Verifying,
    Cancelling,
    Error(DlErrorCode),
}

/// 행에 보여 줄 상태.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Status {
    Missing,
    Partial { pct: u32 },
    Downloading { done: u64, total: u64 },
    Verifying,
    Cancelling,
    Installed,
    System,
    Error(DlErrorCode),
}

/// 행에 둘 수 있는 버튼.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Btn {
    Download,
    Resume,
    Cancel,
    Remove,
    Retry,
}

const ALL_BTNS: [Btn; 5] = [Btn::Download, Btn::Resume, Btn::Cancel, Btn::Remove, Btn::Retry];

#[derive(Debug, Clone, PartialEq, Eq)]
struct View {
    status: Status,
    buttons: Vec<Btn>,
}

/// 설치 상태 + 일시 상태 + unim-voice 설치 여부 → 보여 줄 상태와 버튼.
/// `size` 는 카탈로그의 전체 크기(받다 멈춤 % 계산용). unim-voice 가 없으면 받기 계열 버튼은 뺀다(읽기 전용).
fn compute_view(inst: &InstallState, rs: &RowState, pkg_ok: bool, size: u64) -> View {
    match rs {
        RowState::Downloading { done, total } => {
            return View {
                status: Status::Downloading { done: *done, total: *total },
                buttons: vec![Btn::Cancel],
            }
        }
        RowState::Verifying => return View { status: Status::Verifying, buttons: vec![] },
        RowState::Cancelling => return View { status: Status::Cancelling, buttons: vec![] },
        RowState::Error(code) => {
            // 받다 멈춘 조각이 남아 있으면 다시 시도 곁에 지우기도 보인다.
            let mut buttons = if pkg_ok { vec![Btn::Retry] } else { vec![] };
            if matches!(inst, InstallState::Partial(_)) {
                buttons.push(Btn::Remove);
            }
            return View { status: Status::Error(code.clone()), buttons };
        }
        RowState::Idle => {}
    }
    match inst {
        InstallState::Missing => View {
            status: Status::Missing,
            buttons: if pkg_ok { vec![Btn::Download] } else { vec![] },
        },
        InstallState::Partial(n) => View {
            status: Status::Partial { pct: percent(*n, size) },
            buttons: if pkg_ok { vec![Btn::Resume, Btn::Remove] } else { vec![Btn::Remove] },
        },
        InstallState::InUserDir(_) => View { status: Status::Installed, buttons: vec![Btn::Remove] },
        InstallState::InSystemDir(_) => View { status: Status::System, buttons: vec![] },
    }
}

/// unim-voice 실행 파일이 없을 때(`spawn` 의 NotFound) 쓰는 자체 오류 코드.
const MISSING_BINARY: &str = "missing-binary";

/// 오류 코드 → 번역 키.
fn error_key(code: &DlErrorCode) -> &'static str {
    match code {
        DlErrorCode::Network => "voice_dl_err_network",
        DlErrorCode::Http(_) => "voice_dl_err_http",
        DlErrorCode::NoSpace { need: 0, .. } => "voice_dl_err_no_space_unknown", // 필요한 크기를 모른다
        DlErrorCode::NoSpace { .. } => "voice_dl_err_no_space",
        DlErrorCode::Checksum => "voice_dl_err_checksum",
        DlErrorCode::Busy => "voice_dl_err_busy",
        DlErrorCode::Io => "voice_dl_err_io",
        DlErrorCode::Outdated => "voice_dl_err_outdated",
        DlErrorCode::Other(s) if s == MISSING_BINARY => "voice_dl_err_missing_binary",
        DlErrorCode::UnknownModel | DlErrorCode::Other(_) => "voice_dl_err_other",
    }
}

/// 오류 코드 → 사용자 문구.
fn error_message(code: &DlErrorCode) -> String {
    let key = error_key(code);
    match code {
        DlErrorCode::Http(c) => t!(key, code = c).to_string(),
        DlErrorCode::NoSpace { need, .. } if *need > 0 => t!(key, need = format_size(*need)).to_string(),
        DlErrorCode::UnknownModel => t!(key, code = "unknown-model").to_string(),
        DlErrorCode::Other(s) if s != MISSING_BINARY => t!(key, code = s.as_str()).to_string(),
        _ => t!(key).to_string(),
    }
}

fn status_text(s: &Status) -> String {
    match s {
        Status::Missing => t!("voice_model_state_missing").to_string(),
        Status::Partial { pct } => t!("voice_model_state_partial", pct = pct).to_string(),
        Status::Downloading { done, total } => t!(
            "voice_model_state_downloading",
            pct = percent(*done, *total),
            done = format_size(*done),
            total = format_size(*total)
        )
        .to_string(),
        Status::Verifying => t!("voice_model_state_verifying").to_string(),
        Status::Cancelling => t!("voice_model_state_cancelling").to_string(),
        Status::Installed => t!("voice_model_state_installed").to_string(),
        Status::System => t!("voice_model_state_system").to_string(),
        Status::Error(c) => error_message(c),
    }
}

fn button_label(b: Btn) -> String {
    match b {
        Btn::Download => t!("voice_model_btn_download"),
        Btn::Resume => t!("voice_model_btn_resume"),
        Btn::Cancel => t!("voice_model_btn_cancel"),
        Btn::Remove => t!("voice_model_btn_remove"),
        Btn::Retry => t!("voice_model_btn_retry"),
    }
    .to_string()
}

/// 받기 진행 막대 비율 (0.0~1.0). 크기를 모르면 0.
fn fraction(done: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        (done as f64 / total as f64).clamp(0.0, 1.0)
    }
}

/// 연산 장치 콤보 선택(0 자동 / 1 GPU / 2 CPU) → 설정값.
fn backend_from_index(i: u32) -> VoiceBackend {
    match i {
        1 => VoiceBackend::Gpu,
        2 => VoiceBackend::Cpu,
        _ => VoiceBackend::Auto,
    }
}

/// 권장 모델의 카탈로그 위치 — 장치 조사가 끝나기 전에는 `None`.
fn recommended_index(backend: VoiceBackend, probe: Option<&DeviceProbe>) -> Option<usize> {
    let p = probe?;
    let any_gpu = matches!(p.gpu, GpuProbe::Found(_));
    let gpu = vm::uses_gpu(backend, any_gpu, p.auto_uses_gpu());
    let id = vm::recommended(gpu);
    CATALOG.iter().position(|e| e.id == id)
}

/// `unim-voice` 가 PATH 에 있는가(받기는 이 프로그램이 한다).
fn voice_package_installed() -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join("unim-voice").is_file()))
        .unwrap_or(false)
}

/// 이 모델은 GPU 용(whisper)인가 CPU 용(Qwen)인가 — 행 부제의 "알맞음" 문구.
fn fit_text(e: &CatalogEntry) -> String {
    match e.id {
        unim::config::VoiceModel::WhisperTurbo | unim::config::VoiceModel::WhisperTurboKoDys => {
            t!("voice_model_fit_gpu").to_string()
        }
        _ => t!("voice_model_fit_cpu").to_string(),
    }
}

// ─────────────────────────────────────────────────────────────
// 위젯
// ─────────────────────────────────────────────────────────────

enum Msg {
    Probe(DeviceProbe),
    Dl(usize, DlEvent),
}

struct RowUi {
    row: adw::ActionRow,
    chip: gtk4::Label,
    progress: gtk4::ProgressBar,
    status: gtk4::Label,
    buttons: Vec<(Btn, gtk4::Button)>,
}

struct Inner {
    rows: Vec<RowUi>,
    header: adw::ActionRow,
    note: adw::ActionRow,
    banner: adw::ActionRow,
    banner_btn: gtk4::Button,
    backend_row: adw::ComboRow,
    states: RefCell<Vec<RowState>>,
    jobs: RefCell<Vec<Option<DownloadJob>>>,
    probe: RefCell<Option<DeviceProbe>>,
    pkg_ok: Cell<bool>,
    tx: Sender<Msg>,
}

/// 음성 그룹에 모델 파일 구역(머리글·배너·모델 행들)을 붙인다. `backend_row` 는 연산 장치 콤보 —
/// 값이 바뀌면 권장 모델을 다시 계산한다.
pub fn add_to_group(group: &adw::PreferencesGroup, backend_row: &adw::ComboRow) {
    let (tx, rx) = channel::<Msg>();

    let header = adw::ActionRow::builder()
        .title(t!("group_voice_models"))
        .subtitle(t!("voice_models_desc"))
        .activatable(false)
        .build();
    header.add_css_class("heading");
    let note = adw::ActionRow::builder()
        .title(t!("voice_models_need_package"))
        .activatable(false)
        .visible(false)
        .build();
    note.add_css_class("warning");
    let banner = adw::ActionRow::builder()
        .title(t!("voice_models_banner_title"))
        .activatable(false)
        .visible(false)
        .build();
    banner.add_css_class("accent");
    let banner_btn = gtk4::Button::builder()
        .label(button_label(Btn::Download))
        .valign(gtk4::Align::Center)
        .css_classes(["suggested-action"])
        .build();
    banner.add_suffix(&banner_btn);

    let mut rows = Vec::new();
    for e in CATALOG.iter() {
        rows.push(build_row_ui(e));
    }

    let inner = Rc::new(Inner {
        rows,
        header,
        note,
        banner,
        banner_btn,
        backend_row: backend_row.clone(),
        states: RefCell::new(vec![RowState::Idle; CATALOG.len()]),
        jobs: RefCell::new((0..CATALOG.len()).map(|_| None).collect()),
        probe: RefCell::new(None),
        pkg_ok: Cell::new(voice_package_installed()),
        tx: tx.clone(),
    });

    group.add(&inner.header);
    group.add(&inner.note);
    group.add(&inner.banner);
    for ui in &inner.rows {
        group.add(&ui.row);
    }

    // 버튼 연결 (약한 참조 — 위젯이 Inner 를 붙들지 않게)
    for (i, ui) in inner.rows.iter().enumerate() {
        for (btn, w) in &ui.buttons {
            let weak = Rc::downgrade(&inner);
            let b = *btn;
            w.connect_clicked(move |_| {
                if let Some(inner) = weak.upgrade() {
                    inner.on_button(i, b);
                }
            });
        }
    }
    {
        let weak = Rc::downgrade(&inner);
        inner.banner_btn.connect_clicked(move |_| {
            if let Some(inner) = weak.upgrade() {
                if let Some(i) = inner.recommended() {
                    inner.ask_download(i);
                }
            }
        });
    }
    {
        let weak = Rc::downgrade(&inner);
        backend_row.connect_selected_notify(move |_| {
            if let Some(inner) = weak.upgrade() {
                inner.refresh_all();
            }
        });
    }

    inner.refresh_all();

    // 장치 조사(백그라운드) → 권장 모델
    probe_full_async(move |p| {
        let _ = tx.send(Msg::Probe(p));
    });

    // 사건 펌프 — 메인 스레드에서 채널을 비운다.
    let inner_t = inner;
    glib::timeout_add_local(Duration::from_millis(150), move || {
        if inner_t.header.parent().is_none() {
            return glib::ControlFlow::Break; // 창이 닫혔다
        }
        pump(&inner_t, &rx)
    });
}

fn pump(inner: &Rc<Inner>, rx: &Receiver<Msg>) -> glib::ControlFlow {
    loop {
        match rx.try_recv() {
            Ok(msg) => inner.handle(msg),
            Err(TryRecvError::Empty) => return glib::ControlFlow::Continue,
            Err(TryRecvError::Disconnected) => return glib::ControlFlow::Break,
        }
    }
}

fn build_row_ui(e: &CatalogEntry) -> RowUi {
    let row = adw::ActionRow::builder()
        .title(e.title)
        .subtitle(t!(
            "voice_model_row_subtitle",
            fit = fit_text(e),
            size = format_size(e.size),
            license = e.license
        ))
        .activatable(false)
        .build();
    row.set_tooltip_text(Some(t!("voice_model_row_tooltip", title = e.title).as_ref()));

    let suffix = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk4::Align::Center)
        .build();
    let chip = gtk4::Label::builder()
        .label(t!("voice_model_recommended"))
        .css_classes(["caption-heading", "accent"])
        .visible(false)
        .build();
    let progress = gtk4::ProgressBar::builder()
        .valign(gtk4::Align::Center)
        .width_request(110)
        .visible(false)
        .build();
    let status = gtk4::Label::builder()
        .css_classes(["dim-label"])
        .xalign(1.0)
        .wrap(true)
        .max_width_chars(30)
        .build();
    suffix.append(&chip);
    suffix.append(&progress);
    suffix.append(&status);
    let mut buttons = Vec::new();
    for b in ALL_BTNS {
        let w = gtk4::Button::builder().label(button_label(b)).visible(false).build();
        if matches!(b, Btn::Download | Btn::Resume | Btn::Retry) {
            w.add_css_class("suggested-action");
        }
        suffix.append(&w);
        buttons.push((b, w));
    }
    row.add_suffix(&suffix);
    RowUi { row, chip, progress, status, buttons }
}

impl Inner {
    fn recommended(&self) -> Option<usize> {
        let backend = backend_from_index(self.backend_row.selected());
        recommended_index(backend, self.probe.borrow().as_ref())
    }

    fn handle(self: &Rc<Self>, msg: Msg) {
        match msg {
            Msg::Probe(p) => {
                *self.probe.borrow_mut() = Some(p);
                self.refresh_all();
            }
            Msg::Dl(i, ev) => self.on_dl_event(i, ev),
        }
    }

    fn on_dl_event(&self, i: usize, ev: DlEvent) {
        match ev {
            DlEvent::Start { total, from, .. } => {
                self.set_state(i, RowState::Downloading { done: from, total });
                self.update_row(i);
            }
            DlEvent::Progress { done, total } => {
                // 취소 중에 늦게 온 진행 줄은 무시한다.
                if matches!(self.states.borrow()[i], RowState::Cancelling) {
                    return;
                }
                self.set_state(i, RowState::Downloading { done, total });
                self.update_progress(i);
            }
            DlEvent::Verifying => {
                self.set_state(i, RowState::Verifying);
                self.update_row(i);
            }
            DlEvent::Done(_) => {
                self.set_state(i, RowState::Idle);
                self.refresh_all();
            }
            DlEvent::Error { code, .. } => {
                self.set_state(i, RowState::Error(code));
                self.refresh_all();
            }
            DlEvent::Exited(_) => {
                self.jobs.borrow_mut()[i] = None;
                // 오류·완료 없이 끝났다(취소·끊김) — 파일 상태로 돌아간다(받다 멈춤 등).
                let busy = matches!(
                    self.states.borrow()[i],
                    RowState::Downloading { .. } | RowState::Verifying | RowState::Cancelling
                );
                if busy {
                    self.set_state(i, RowState::Idle);
                }
                self.refresh_all();
            }
        }
    }

    fn set_state(&self, i: usize, s: RowState) {
        self.states.borrow_mut()[i] = s;
    }

    fn on_button(self: &Rc<Self>, i: usize, b: Btn) {
        match b {
            Btn::Download | Btn::Resume | Btn::Retry => self.ask_download(i),
            Btn::Cancel => {
                if let Some(job) = self.jobs.borrow()[i].as_ref() {
                    job.cancel();
                    self.set_state(i, RowState::Cancelling);
                    self.update_row(i);
                }
            }
            Btn::Remove => self.ask_remove(i),
        }
    }

    fn parent_window(&self) -> Option<gtk4::Window> {
        self.header.root().and_then(|r| r.downcast::<gtk4::Window>().ok())
    }

    // ── 동의 대화상자 ────────────────────────────────────────

    fn ask_download(self: &Rc<Self>, i: usize) {
        let e = &CATALOG[i];
        let esc = |s: &str| glib::markup_escape_text(s).to_string();
        let dest = vm::user_dir().map(|d| d.display().to_string()).unwrap_or_else(|| "-".into());
        let repo_link = format!(
            "<a href=\"{}\">{}</a>",
            esc(e.page_url),
            esc(e.repo)
        );
        let body = [
            esc(&t!("voice_dl_consent_body")),
            String::new(),
            t!("voice_dl_consent_model", title = esc(e.title), file = esc(e.file)).to_string(),
            t!("voice_dl_consent_source", repo = repo_link).to_string(),
            t!("voice_dl_consent_license", license = esc(e.license)).to_string(),
            t!("voice_dl_consent_size", size = format_size(e.size)).to_string(),
            t!("voice_dl_consent_dest", dir = esc(&dest)).to_string(),
            String::new(),
            esc(&t!("voice_dl_consent_note_gui")),
        ]
        .join("\n");

        let dlg = adw::MessageDialog::new(
            self.parent_window().as_ref(),
            Some(&t!("voice_dl_consent_title")),
            None,
        );
        dlg.set_body(&body);
        dlg.set_body_use_markup(true);
        dlg.add_response("cancel", &t!("voice_model_btn_cancel"));
        dlg.add_response("ok", &t!("voice_dl_consent_ok", size = format_size(e.size)));
        dlg.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        dlg.set_default_response(Some("cancel"));
        dlg.set_close_response("cancel");
        let weak: Weak<Inner> = Rc::downgrade(self);
        dlg.connect_response(None, move |_, resp| {
            if resp == "ok" {
                if let Some(inner) = weak.upgrade() {
                    inner.start_job(i);
                }
            }
        });
        dlg.present();
    }

    /// 동의 대화상자에서 [받기]를 누른 뒤에만 불린다.
    fn start_job(self: &Rc<Self>, i: usize) {
        if self.jobs.borrow()[i].is_some() {
            return;
        }
        let tx = self.tx.clone();
        let spawned = DownloadJob::spawn(CATALOG[i].id, move |ev| {
            let _ = tx.send(Msg::Dl(i, ev));
        });
        match spawned {
            Ok(job) => {
                self.jobs.borrow_mut()[i] = Some(job);
                self.set_state(i, RowState::Downloading { done: 0, total: CATALOG[i].size });
            }
            Err(e) => {
                let code = if e.kind() == std::io::ErrorKind::NotFound {
                    self.pkg_ok.set(false);
                    DlErrorCode::Other(MISSING_BINARY.into())
                } else {
                    DlErrorCode::Io
                };
                self.set_state(i, RowState::Error(code));
            }
        }
        self.refresh_all();
    }

    // ── 지우기 ───────────────────────────────────────────────

    fn ask_remove(self: &Rc<Self>, i: usize) {
        let e = &CATALOG[i];
        let dlg = adw::MessageDialog::new(
            self.parent_window().as_ref(),
            Some(&t!("voice_dl_remove_title")),
            Some(&t!(
                "voice_model_remove_confirm",
                title = e.title,
                size = format_size(e.size)
            )),
        );
        dlg.add_response("cancel", &t!("voice_model_btn_cancel"));
        dlg.add_response("remove", &t!("voice_model_btn_remove"));
        dlg.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        dlg.set_default_response(Some("cancel"));
        dlg.set_close_response("cancel");
        let weak: Weak<Inner> = Rc::downgrade(self);
        dlg.connect_response(None, move |_, resp| {
            if resp != "remove" {
                return;
            }
            let Some(inner) = weak.upgrade() else { return };
            match remove_model(CATALOG[i].id) {
                Ok(_) => {
                    inner.set_state(i, RowState::Idle);
                    crate::settings_dialog::show_toast(&t!(
                        "voice_model_toast_removed",
                        title = CATALOG[i].title
                    ));
                }
                // 다른 창이 받는 중이면 그렇게 알린다
                Err(err) if is_busy(&err) => crate::settings_dialog::show_toast(&t!("voice_dl_err_busy")),
                Err(err) => crate::settings_dialog::show_toast(&t!(
                    "voice_model_toast_remove_failed",
                    err = err.to_string()
                )),
            }
            inner.refresh_all();
        });
        dlg.present();
    }

    // ── 화면 갱신 (위젯 속성만 바꾼다 — 다시 짓지 않는다) ────

    fn refresh_all(&self) {
        let pkg = voice_package_installed();
        self.pkg_ok.set(pkg);
        self.note.set_visible(!pkg);
        let rec = self.recommended();
        for i in 0..self.rows.len() {
            self.rows[i].chip.set_visible(rec == Some(i));
            self.update_row(i);
        }
        self.update_banner(rec);
    }

    fn update_banner(&self, rec: Option<usize>) {
        let all_idle = self.states.borrow().iter().all(|s| matches!(s, RowState::Idle));
        let show = self.pkg_ok.get() && all_idle && !vm::any_model_installed();
        match (show, rec) {
            (true, Some(i)) => {
                self.banner.set_title(&t!("voice_models_banner", name = CATALOG[i].title));
                self.banner.set_visible(true);
            }
            _ => self.banner.set_visible(false),
        }
    }

    /// 진행 줄만 가볍게 갱신 (파일 시스템을 보지 않는다).
    fn update_progress(&self, i: usize) {
        let rs = self.states.borrow()[i].clone();
        if let RowState::Downloading { done, total } = rs {
            let ui = &self.rows[i];
            ui.progress.set_fraction(fraction(done, total));
            ui.status.set_text(&status_text(&Status::Downloading { done, total }));
        }
    }

    fn update_row(&self, i: usize) {
        let rs = self.states.borrow()[i].clone();
        let inst = match rs {
            RowState::Idle | RowState::Error(_) => vm::install_state_default(CATALOG[i].id),
            _ => InstallState::Missing,
        };
        let view = compute_view(&inst, &rs, self.pkg_ok.get(), CATALOG[i].size);
        let ui = &self.rows[i];

        ui.status.set_text(&status_text(&view.status));
        if matches!(view.status, Status::Error(_)) {
            ui.status.add_css_class("error");
            ui.status.remove_css_class("dim-label");
        } else {
            ui.status.remove_css_class("error");
            ui.status.add_css_class("dim-label");
        }
        match &view.status {
            Status::Downloading { done, total } => {
                ui.progress.set_visible(true);
                ui.progress.set_fraction(fraction(*done, *total));
            }
            Status::Verifying => {
                ui.progress.set_visible(true);
                ui.progress.set_fraction(1.0);
            }
            _ => ui.progress.set_visible(false),
        }

        // 눌러 둔 버튼이 사라지면 초점이 허공으로 가므로, 남는 버튼으로 옮긴다.
        let had_focus = ui.buttons.iter().any(|(_, w)| w.has_focus());
        for (b, w) in &ui.buttons {
            w.set_visible(view.buttons.contains(b));
        }
        if had_focus {
            if let Some((_, w)) = ui.buttons.iter().find(|(_, w)| w.is_visible()) {
                w.grab_focus();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const SIZE: u64 = 1000;

    fn view(inst: InstallState, rs: RowState, pkg: bool) -> View {
        compute_view(&inst, &rs, pkg, SIZE)
    }

    #[test]
    fn missing_offers_download_only_with_package() {
        let v = view(InstallState::Missing, RowState::Idle, true);
        assert_eq!(v.status, Status::Missing);
        assert_eq!(v.buttons, vec![Btn::Download]);
        let v = view(InstallState::Missing, RowState::Idle, false);
        assert!(v.buttons.is_empty());
    }

    #[test]
    fn partial_shows_percent_and_resume_remove() {
        let v = view(InstallState::Partial(250), RowState::Idle, true);
        assert_eq!(v.status, Status::Partial { pct: 25 });
        assert_eq!(v.buttons, vec![Btn::Resume, Btn::Remove]);
        // 패키지가 없어도 지우기는 된다
        let v = view(InstallState::Partial(250), RowState::Idle, false);
        assert_eq!(v.buttons, vec![Btn::Remove]);
    }

    #[test]
    fn installed_user_vs_system() {
        let u = view(InstallState::InUserDir(PathBuf::from("/x")), RowState::Idle, true);
        assert_eq!((u.status, u.buttons), (Status::Installed, vec![Btn::Remove]));
        let s = view(InstallState::InSystemDir(PathBuf::from("/y")), RowState::Idle, true);
        assert_eq!((s.status, s.buttons), (Status::System, vec![]));
    }

    #[test]
    fn transient_states_override_install_state() {
        let d = view(InstallState::Partial(10), RowState::Downloading { done: 5, total: 10 }, true);
        assert_eq!(d.buttons, vec![Btn::Cancel]);
        assert!(view(InstallState::Missing, RowState::Verifying, true).buttons.is_empty());
        assert!(view(InstallState::Missing, RowState::Cancelling, true).buttons.is_empty());
        let e = view(InstallState::Missing, RowState::Error(DlErrorCode::Network), true);
        assert_eq!(e.buttons, vec![Btn::Retry]);
        assert!(view(InstallState::Missing, RowState::Error(DlErrorCode::Network), false)
            .buttons
            .is_empty());
    }

    #[test]
    fn error_keys_cover_every_code() {
        assert_eq!(error_key(&DlErrorCode::Network), "voice_dl_err_network");
        assert_eq!(error_key(&DlErrorCode::Http(404)), "voice_dl_err_http");
        assert_eq!(error_key(&DlErrorCode::NoSpace { need: 1, avail: 0 }), "voice_dl_err_no_space");
        assert_eq!(error_key(&DlErrorCode::Checksum), "voice_dl_err_checksum");
        assert_eq!(error_key(&DlErrorCode::Busy), "voice_dl_err_busy");
        assert_eq!(error_key(&DlErrorCode::Io), "voice_dl_err_io");
        assert_eq!(error_key(&DlErrorCode::Outdated), "voice_dl_err_outdated");
        assert_eq!(error_key(&DlErrorCode::UnknownModel), "voice_dl_err_other");
        assert_eq!(error_key(&DlErrorCode::Other("x".into())), "voice_dl_err_other");
        assert_eq!(
            error_key(&DlErrorCode::Other(MISSING_BINARY.into())),
            "voice_dl_err_missing_binary"
        );
    }

    #[test]
    fn fraction_is_clamped() {
        assert_eq!(fraction(0, 0), 0.0);
        assert_eq!(fraction(5, 10), 0.5);
        assert_eq!(fraction(20, 10), 1.0);
    }

    #[test]
    fn recommendation_follows_device() {
        // 장치 조사 전에는 권장 없음
        assert_eq!(recommended_index(VoiceBackend::Auto, None), None);
        let gpu = DeviceProbe {
            gpu: GpuProbe::Found(vec![unim_gui_common::voice_devices::GpuInfo {
                kind: "vulkan".into(),
                name: "X".into(),
            }]),
            auto_gpu: Some(true),
        };
        let cpu = DeviceProbe { gpu: GpuProbe::None, auto_gpu: Some(false) };
        let idx = |id| CATALOG.iter().position(|e| e.id == id);
        assert_eq!(
            recommended_index(VoiceBackend::Auto, Some(&gpu)),
            idx(unim::config::VoiceModel::WhisperTurbo)
        );
        assert_eq!(
            recommended_index(VoiceBackend::Auto, Some(&cpu)),
            idx(unim::config::VoiceModel::Qwen3Asr06b)
        );
        // GPU 가 있어도 CPU 로 못 박으면 Qwen
        assert_eq!(
            recommended_index(VoiceBackend::Cpu, Some(&gpu)),
            idx(unim::config::VoiceModel::Qwen3Asr06b)
        );
    }

    #[test]
    fn backend_index_mapping() {
        assert_eq!(backend_from_index(0), VoiceBackend::Auto);
        assert_eq!(backend_from_index(1), VoiceBackend::Gpu);
        assert_eq!(backend_from_index(2), VoiceBackend::Cpu);
    }

    #[test]
    fn catalog_never_offers_dysarthria_models() {
        for e in CATALOG.iter() {
            assert!(!format!("{:?}", e.id).contains("KoDys"));
        }
    }
}
