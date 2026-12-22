//! 음성 입력 카드의 "인식 모델 파일" 구역(Linux 전용) — 받기·이어 받기·취소·지우기.
//!
//! 규칙: 사용자가 동의 창에서 **받기**를 누르기 전에는 아무것도 받지 않는다. 받기 자체는
//! `unim_gui_common::voice_model_download` 가 `unim-voice --download-model` 자식 프로세스로 한다.
//! 이 파일은 (1) 행·문구를 만드는 **순수 함수**(테스트 대상)와 (2) Slint 배선(UI 스레드 전용 상태)으로 나뉜다.

use std::cell::RefCell;
use std::rc::Rc;

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use unim::config::{VoiceEngine, VoiceModel};
use unim::voice_models::{self, CatalogEntry, InstallState, CATALOG};
use unim_gui_common::voice_devices::{DeviceProbe, GpuProbe};
use unim_gui_common::voice_model_download::{
    format_size, is_busy, percent, remove_model as remove_files, DlErrorCode, DlEvent, DownloadJob,
};

use crate::voice_page::voice_backend_from_index;
use crate::{SettingsWindow, Tr, VoiceModelRow};

// ───────────────────────── 순수 부분 ─────────────────────────

/// `{0}`·`{1}`… 자리표시를 채운다(번역문에서도 같은 표기를 쓴다).
pub fn fill(tpl: &str, args: &[&str]) -> String {
    let mut out = tpl.to_string();
    for (i, a) in args.iter().enumerate() {
        out = out.replace(&format!("{{{i}}}"), a);
    }
    out
}

/// 화면 문구 모음 — 실행 중에는 `Tr` 전역(@tr 번역)에서 읽는다.
#[derive(Clone, Debug, Default)]
pub struct Labels {
    pub banner: String,
    pub fit_gpu: String,
    pub fit_cpu: String,
    pub fit_dysarthria: String,
    pub missing: String,
    pub partial: String,
    pub downloading: String,
    pub verifying: String,
    pub installed: String,
    pub system: String,
    pub btn_download: String,
    pub btn_resume: String,
    pub btn_retry: String,
    pub btn_remove: String,
    pub need_package: String,
    pub consent_title: String,
    pub consent_body: String,
    pub consent_model: String,
    pub consent_source: String,
    pub consent_license: String,
    pub consent_size: String,
    pub consent_dest: String,
    pub consent_note: String,
    pub consent_ok: String,
    pub remove_title: String,
    pub remove_body: String,
    pub remove_failed: String,
    pub interrupted: String,
    pub err_network: String,
    pub err_http: String,
    pub err_no_space: String,
    /// 필요한 크기를 모를 때(받는 도중 가득 참)
    pub err_no_space_unknown: String,
    pub err_checksum: String,
    pub err_busy: String,
    pub err_io: String,
    pub err_missing_binary: String,
    pub err_outdated: String,
    pub err_other: String,
}

impl Labels {
    fn from_ui(ui: &SettingsWindow) -> Self {
        let t = ui.global::<Tr>();
        let s = |v: SharedString| v.to_string();
        Self {
            banner: s(t.get_voice_models_banner()),
            fit_gpu: s(t.get_voice_model_fit_gpu()),
            fit_cpu: s(t.get_voice_model_fit_cpu()),
            fit_dysarthria: s(t.get_voice_model_fit_dysarthria()),
            missing: s(t.get_voice_state_missing()),
            partial: s(t.get_voice_state_partial()),
            downloading: s(t.get_voice_state_downloading()),
            verifying: s(t.get_voice_state_verifying()),
            installed: s(t.get_voice_state_installed()),
            system: s(t.get_voice_state_system()),
            btn_download: s(t.get_voice_btn_download()),
            btn_resume: s(t.get_voice_btn_resume()),
            btn_retry: s(t.get_voice_btn_retry()),
            btn_remove: s(t.get_voice_btn_remove()),
            need_package: s(t.get_voice_models_need_package()),
            consent_title: s(t.get_voice_consent_title()),
            consent_body: s(t.get_voice_consent_body()),
            consent_model: s(t.get_voice_consent_model()),
            consent_source: s(t.get_voice_consent_source()),
            consent_license: s(t.get_voice_consent_license()),
            consent_size: s(t.get_voice_consent_size()),
            consent_dest: s(t.get_voice_consent_dest()),
            consent_note: s(t.get_voice_consent_note()),
            consent_ok: s(t.get_voice_consent_ok()),
            remove_title: s(t.get_voice_remove_title()),
            remove_body: s(t.get_voice_remove_body()),
            remove_failed: s(t.get_voice_remove_failed()),
            interrupted: s(t.get_voice_dl_interrupted()),
            err_network: s(t.get_voice_dl_err_network()),
            err_http: s(t.get_voice_dl_err_http()),
            err_no_space: s(t.get_voice_dl_err_no_space()),
            err_no_space_unknown: s(t.get_voice_dl_err_no_space_unknown()),
            err_checksum: s(t.get_voice_dl_err_checksum()),
            err_busy: s(t.get_voice_dl_err_busy()),
            err_io: s(t.get_voice_dl_err_io()),
            err_missing_binary: s(t.get_voice_dl_err_missing_binary()),
            err_outdated: s(t.get_voice_dl_err_outdated()),
            err_other: s(t.get_voice_dl_err_other()),
        }
    }
}

/// 한 모델의 실행 중 상태(디스크 상태와는 따로 — 받는 중·오류는 파일만 봐서는 모른다).
#[derive(Clone, Debug, PartialEq, Default)]
pub enum Runtime {
    #[default]
    Idle,
    Downloading { done: u64, total: u64 },
    Verifying,
    Error(String),
}

/// 한 줄의 화면 내용(Slint `VoiceModelRow` 로 옮기기 전의 순수 값).
#[derive(Clone, Debug, PartialEq)]
pub struct RowView {
    pub id: String,
    pub title: String,
    pub detail: String,
    pub status: String,
    pub progress: f32,
    /// 진행 막대 표시.
    pub bar: ProgressBarView,
    pub status_error: bool,
    pub recommended: bool,
    pub download_label: String,
    /// 누를 수 있는 단추.
    pub actions: RowActions,
}

/// 한 줄의 진행 막대 표시.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProgressBarView {
    pub show: bool,
    /// 전체 크기를 몰라 움직이는 막대로 보인다.
    pub indeterminate: bool,
}

/// 한 줄에서 누를 수 있는 단추.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowActions {
    pub download: bool,
    pub cancel: bool,
    pub remove: bool,
}

/// 오류 코드 → 번역된 문장 (CLI 의 `voice_dl_err_*` 와 같은 문구).
pub fn error_message(code: &DlErrorCode, detail: &str, l: &Labels) -> String {
    match code {
        DlErrorCode::Network => l.err_network.clone(),
        DlErrorCode::Http(c) => fill(&l.err_http, &[&c.to_string()]),
        DlErrorCode::NoSpace { need: 0, .. } => l.err_no_space_unknown.clone(),
        DlErrorCode::NoSpace { need, .. } => fill(&l.err_no_space, &[&format_size(*need)]),
        DlErrorCode::Checksum => l.err_checksum.clone(),
        DlErrorCode::Busy => l.err_busy.clone(),
        DlErrorCode::Io => l.err_io.clone(),
        DlErrorCode::Outdated => l.err_outdated.clone(),
        DlErrorCode::UnknownModel | DlErrorCode::Other(_) => {
            let d = match code {
                DlErrorCode::Other(s) if !s.is_empty() => s.as_str(),
                _ => detail,
            };
            fill(&l.err_other, &[d])
        }
    }
}

/// 카탈로그 항목의 용도 설명("GPU 권장"·"CPU 권장"·"구음장애 음성에 맞춤").
fn fit_label<'a>(entry: &CatalogEntry, l: &'a Labels) -> &'a str {
    match entry.fit {
        voice_models::Fit::Gpu => &l.fit_gpu,
        voice_models::Fit::Cpu => &l.fit_cpu,
        voice_models::Fit::Dysarthria => &l.fit_dysarthria,
    }
}

/// 한 줄을 만든다. `pkg_ok` = unim-voice 가 설치돼 받기를 시작할 수 있는가(아니면 읽기 전용).
pub fn build_row(
    entry: &CatalogEntry,
    install: &InstallState,
    rt: &Runtime,
    recommended: bool,
    pkg_ok: bool,
    l: &Labels,
) -> RowView {
    let mut v = RowView {
        id: entry.id.to_string(),
        title: entry.title.to_string(),
        detail: format!("{} · {} · {}", fit_label(entry, l), format_size(voice_models::total_size(entry)), entry.license),
        status: String::new(),
        progress: 0.0,
        bar: ProgressBarView::default(),
        status_error: false,
        recommended,
        download_label: String::new(),
        actions: RowActions::default(),
    };
    let removable = matches!(install, InstallState::Partial(_) | InstallState::InUserDir(_));
    match rt {
        Runtime::Downloading { done, total } => {
            v.bar.show = true;
            v.actions.cancel = true;
            if *total == 0 {
                v.bar.indeterminate = true;
                v.status = fill(&l.downloading, &["0", &format_size(*done), "?"]);
            } else {
                v.progress = unim_num::f64_to_f32((unim_num::u64_to_f64(*done) / unim_num::u64_to_f64(*total)).clamp(0.0, 1.0));
                v.status = fill(
                    &l.downloading,
                    &[&percent(*done, *total).to_string(), &format_size(*done), &format_size(*total)],
                );
            }
        }
        Runtime::Verifying => {
            v.bar.show = true;
            v.bar.indeterminate = true;
            v.status.clone_from(&l.verifying);
        }
        Runtime::Error(msg) => {
            v.status.clone_from(msg);
            v.status_error = true;
            v.actions.download = pkg_ok;
            v.download_label.clone_from(&l.btn_retry);
            v.actions.remove = removable;
        }
        Runtime::Idle => match install {
            InstallState::Missing => {
                v.status.clone_from(&l.missing);
                v.actions.download = pkg_ok;
                v.download_label.clone_from(&l.btn_download);
            }
            InstallState::Partial(n) => {
                v.status = fill(&l.partial, &[&percent(*n, voice_models::total_size(entry)).to_string()]);
                v.actions.download = pkg_ok;
                v.download_label.clone_from(&l.btn_resume);
                v.actions.remove = true;
            }
            InstallState::InUserDir(_) => {
                v.status.clone_from(&l.installed);
                v.actions.remove = true;
            }
            InstallState::InSystemDir(_) => v.status.clone_from(&l.system),
        },
    }
    v
}

/// 배너 문구 — 모델이 하나도 없고, 받을 수 있고, 지금 받는 중이 아닐 때만. 빈 문자열이면 숨김.
pub fn banner_text(any_installed: bool, pkg_ok: bool, downloading: bool, rec_title: &str, l: &Labels) -> String {
    if any_installed || !pkg_ok || downloading {
        String::new()
    } else {
        fill(&l.banner, &[rec_title])
    }
}

/// 동의 창 본문 — 모델·출처·라이선스·크기·저장 위치와 데이터 요금 안내.
pub fn consent_text(entry: &CatalogEntry, dest: &str, l: &Labels) -> String {
    [
        l.consent_body.clone(),
        String::new(),
        fill(&l.consent_model, &[entry.title, entry.file]),
        fill(&l.consent_source, &[entry.repo]),
        fill(&l.consent_license, &[entry.license]),
        fill(&l.consent_size, &[&format_size(voice_models::total_size(entry))]),
        fill(&l.consent_dest, &[dest]),
        String::new(),
        // 배포처가 정한 출처·라이선스 고지(있으면 그대로)
        entry.notice.map(|n| format!("{n}\n")).unwrap_or_default(),
        l.consent_note.clone(),
    ]
    .join("\n")
}

/// unim-voice 가 설치돼 있는가(`DownloadJob::spawn` 이 같은 규칙으로 찾는다 — Unix 는 PATH, Windows 는 MSI 위치·`voice\`·PATH).
pub fn voice_package_installed() -> bool {
    unim_gui_common::voice_devices::voice_exe_path().is_some()
}

// ───────────────────────── Slint 배선 (UI 스레드 전용) ─────────────────────────

enum Pending {
    Download(VoiceModel),
    Remove(VoiceModel),
}

struct State {
    rt: Vec<Runtime>,
    /// (모델, 세대, 작업). 세대가 다른 늦은 이벤트(취소 직후 등)는 무시한다.
    jobs: Vec<(VoiceModel, u64, DownloadJob)>,
    next_gen: u64,
    pending: Option<Pending>,
    probe: Option<DeviceProbe>,
    pkg_ok: bool,
    rows: Rc<VecModel<VoiceModelRow>>,
    /// 진행 표시를 퍼센트가 바뀔 때만 갱신하기 위한 마지막 값.
    last_pct: Vec<Option<u32>>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

fn index_of(m: &VoiceModel) -> Option<usize> {
    CATALOG.iter().position(|e| e.id == m.as_str())
}

fn to_slint(v: RowView) -> VoiceModelRow {
    VoiceModelRow {
        id: v.id.into(),
        title: v.title.into(),
        detail: v.detail.into(),
        status: v.status.into(),
        progress: v.progress,
        show_progress: v.bar.show,
        indeterminate: v.bar.indeterminate,
        status_error: v.status_error,
        recommended: v.recommended,
        can_download: v.actions.download,
        download_label: v.download_label.into(),
        can_cancel: v.actions.cancel,
        can_remove: v.actions.remove,
    }
}

/// 지금 연산 장치 설정·조사 결과로 이 컴퓨터에 권장하는 모델.
fn recommended_now(ui: &SettingsWindow, probe: Option<&DeviceProbe>) -> VoiceModel {
    let backend = voice_backend_from_index(ui.get_voice_backend_index());
    let (any_gpu, any_discrete) = match probe {
        Some(p) => (matches!(p.gpu, GpuProbe::Found(_)), p.auto_uses_gpu()),
        None => (false, false), // 조사 전: 안전하게 CPU 용
    };
    let engine = crate::voice_page::voice_engine_from_index(ui.get_voice_engine_index());
    let gpu = voice_models::uses_gpu(backend, any_gpu, any_discrete);
    voice_models::recommended_available(gpu, engine, |e| !matches!(probe, Some(p) if !p.has_engine(e)))
}

/// 인식 모델이 자동일 때 서비스가 실제로 쓸 모델 — 자동 순서에서 받아 둔 첫 모델, 없으면 권장 모델
/// (장치 조사 전이면 CPU 기준). 모델 옵션 콤보의 첫 선택에 쓴다.
pub fn auto_pick_here(ui: &SettingsWindow) -> VoiceModel {
    STATE.with(|s| {
        let b = s.borrow();
        let probe = b.as_ref().and_then(|st| st.probe.as_ref());
        let backend = voice_backend_from_index(ui.get_voice_backend_index());
        let (any_gpu, any_discrete) = match probe {
            Some(p) => (matches!(p.gpu, GpuProbe::Found(_)), p.auto_uses_gpu()),
            None => (false, false),
        };
        let gpu = voice_models::uses_gpu(backend, any_gpu, any_discrete);
        let engine = crate::voice_page::voice_engine_from_index(ui.get_voice_engine_index());
        let dirs = voice_models::search_dirs();
        voice_models::auto_order_for(gpu, engine)
            .into_iter()
            .find(|m| voice_models::find_model(&dirs, m).is_some())
            .unwrap_or_else(|| recommended_now(ui, probe))
    })
}

/// 행·배너·안내를 다시 그린다. 행은 같은 모델 객체를 제자리에서 고쳐 스크롤 위치가 그대로 남는다.
fn refresh(ui: &SettingsWindow) {
    let l = Labels::from_ui(ui);
    let Some((views, banner, banner_id, note)) = with_state(|st| {
        let rec = recommended_now(ui, st.probe.as_ref());
        // 엔진 콤보가 고른 엔진의 모델만 보인다(자동이면 전부).
        let engine = crate::voice_page::voice_engine_from_index(ui.get_voice_engine_index());
        let views: Vec<RowView> = CATALOG
            .iter()
            .enumerate()
            .filter(|(_, e)| engine == VoiceEngine::Auto || e.engine == engine)
            .filter(|(_, e)| !matches!(&st.probe, Some(p) if !p.has_engine(e.engine)))
            .map(|(i, e)| {
                let m = VoiceModel::catalog(e.id);
                build_row(e, &voice_models::install_state_default(&m), &st.rt[i], m == rec, st.pkg_ok, &l)
            })
            .collect();
        let rec_title = voice_models::catalog_entry(&rec).map(|e| e.title).unwrap_or_default();
        let downloading = !st.jobs.is_empty();
        let banner = banner_text(voice_models::any_model_installed(), st.pkg_ok, downloading, rec_title, &l);
        let note = if st.pkg_ok { String::new() } else { l.need_package.clone() };
        (views, banner, rec.as_str().to_string(), note)
    }) else {
        return;
    };
    let rows = with_state(|st| st.rows.clone()).expect("state");
    let n = views.len();
    for (i, v) in views.into_iter().enumerate() {
        let row = to_slint(v);
        if i < rows.row_count() {
            rows.set_row_data(i, row);
        } else {
            rows.push(row);
        }
    }
    // 엔진을 좁혀 행이 줄었으면 남은 줄을 지운다.
    while rows.row_count() > n {
        rows.remove(rows.row_count() - 1);
    }
    ui.set_voice_models_banner(banner.into());
    ui.set_voice_models_banner_id(banner_id.into());
    ui.set_voice_models_note(note.into());
}

fn handle_event(ui: &SettingsWindow, model: &VoiceModel, generation: u64, ev: DlEvent) {
    let l = Labels::from_ui(ui);
    let Some(i) = index_of(model) else { return };
    let mut need_refresh = true;
    let ok = with_state(|st| {
        if !st.jobs.iter().any(|(m, g, _)| m == model && *g == generation) {
            return false; // 취소했거나 새 작업으로 바뀐 뒤의 늦은 이벤트
        }
        match ev {
            DlEvent::Start { total, from, .. } => st.rt[i] = Runtime::Downloading { done: from, total },
            DlEvent::Progress { done, total } => {
                let pct = percent(done, total);
                if st.last_pct[i] == Some(pct) {
                    need_refresh = false; // 퍼센트가 같으면 다시 그릴 필요 없다
                }
                st.last_pct[i] = Some(pct);
                st.rt[i] = Runtime::Downloading { done, total };
            }
            DlEvent::Verifying => st.rt[i] = Runtime::Verifying,
            DlEvent::Done(_) => {
                st.rt[i] = Runtime::Idle; // 음성 서비스는 켤 때 새 파일을 스스로 찾는다
            }
            DlEvent::Error { code, detail } => {
                st.rt[i] = Runtime::Error(error_message(&code, &detail, &l));
            }
            DlEvent::Exited(code) => {
                st.jobs.retain(|(m, g, _)| !(m == model && *g == generation));
                st.last_pct[i] = None;
                if matches!(st.rt[i], Runtime::Downloading { .. } | Runtime::Verifying) {
                    // 결과 없이 끝남(죽음·끊김) — 이어 받을 수 있다고 알린다
                    st.rt[i] = if code == 0 { Runtime::Idle } else { Runtime::Error(l.interrupted.clone()) };
                }
            }
        }
        true
    })
    .unwrap_or(false);
    if !ok {
        return;
    }
    if need_refresh {
        refresh(ui);
    }
}

fn start_download(ui: &SettingsWindow, model: VoiceModel) {
    let Some(i) = index_of(&model) else { return };
    let l = Labels::from_ui(ui);
    let weak = ui.as_weak();
    let generation = with_state(|st| {
        st.next_gen += 1;
        st.next_gen
    })
    .unwrap_or(0);
    let for_events = model.clone();
    let result = DownloadJob::spawn(model.clone(), move |ev| {
        let m = for_events.clone();
        let _ = weak.upgrade_in_event_loop(move |ui| handle_event(&ui, &m, generation, ev));
    });
    with_state(|st| match result {
        Ok(job) => {
            st.rt[i] = Runtime::Downloading { done: 0, total: 0 };
            st.last_pct[i] = None;
            st.jobs.push((model, generation, job));
        }
        Err(e) => {
            if e.kind() == std::io::ErrorKind::NotFound {
                st.pkg_ok = false;
                st.rt[i] = Runtime::Error(l.err_missing_binary.clone());
            } else {
                st.rt[i] = Runtime::Error(l.err_io.clone());
            }
        }
    });
    refresh(ui);
}

fn remove_model(ui: &SettingsWindow, model: &VoiceModel) {
    let Some(i) = index_of(model) else { return };
    let l = Labels::from_ui(ui);
    match remove_files(model) {
        Ok(_) => {
            with_state(|st| st.rt[i] = Runtime::Idle);
        }
        Err(e) => {
            // 다른 창이 받는 중이면 그렇게 알린다
            let msg = if is_busy(&e) { l.err_busy.clone() } else { l.remove_failed.clone() };
            with_state(|st| st.rt[i] = Runtime::Error(msg));
        }
    }
    refresh(ui);
}

/// 받기·지우기 단추를 잇는다. 둘 다 확인 창부터 띄운다.
fn wire_requests(ui: &SettingsWindow) {
    ui.on_voice_model_download({
        let weak = ui.as_weak();
        move |id| {
            let Some(ui) = weak.upgrade() else { return };
            let Some(m) = VoiceModel::parse(id.as_str()) else { return };
            let Some(entry) = voice_models::catalog_entry(&m) else { return };
            // 이미 받는 중이면 무시, 아니면 동의 창부터 — 동의 전에는 아무것도 받지 않는다.
            if with_state(|st| st.jobs.iter().any(|(jm, _, _)| *jm == m)).unwrap_or(true) {
                return;
            }
            let l = Labels::from_ui(&ui);
            let dest = voice_models::user_dir().map(|p| p.display().to_string()).unwrap_or_default();
            ui.set_voice_dialog_danger(false);
            ui.set_voice_dialog_title(l.consent_title.clone().into());
            ui.set_voice_dialog_text(consent_text(entry, &dest, &l).into());
            ui.set_voice_dialog_ok_label(fill(&l.consent_ok, &[&format_size(voice_models::total_size(entry))]).into());
            with_state(|st| st.pending = Some(Pending::Download(m)));
            ui.set_voice_dialog_visible(true);
        }
    });
    ui.on_voice_model_remove({
        let weak = ui.as_weak();
        move |id| {
            let Some(ui) = weak.upgrade() else { return };
            let Some(m) = VoiceModel::parse(id.as_str()) else { return };
            let Some(entry) = voice_models::catalog_entry(&m) else { return };
            let l = Labels::from_ui(&ui);
            ui.set_voice_dialog_danger(true);
            ui.set_voice_dialog_title(l.remove_title.clone().into());
            ui.set_voice_dialog_text(fill(&l.remove_body, &[entry.title, &format_size(voice_models::total_size(entry))]).into());
            ui.set_voice_dialog_ok_label(l.btn_remove.clone().into());
            with_state(|st| st.pending = Some(Pending::Remove(m)));
            ui.set_voice_dialog_visible(true);
        }
    });
}

/// 설정 창에 배선한다 — 창을 만든 직후 한 번(Linux).
pub fn wire(ui: &SettingsWindow) {
    let rows = Rc::new(VecModel::<VoiceModelRow>::default());
    ui.set_voice_model_rows(ModelRc::from(rows.clone()));
    STATE.with(|s| {
        *s.borrow_mut() = Some(State {
            rt: vec![Runtime::Idle; CATALOG.len()],
            jobs: Vec::new(),
            next_gen: 0,
            pending: None,
            probe: None,
            pkg_ok: voice_package_installed(),
            rows,
            last_pct: vec![None; CATALOG.len()],
        });
    });

    wire_requests(ui);
    ui.on_voice_model_cancel({
        let weak = ui.as_weak();
        move |id| {
            let Some(ui) = weak.upgrade() else { return };
            let Some(m) = VoiceModel::parse(id.as_str()) else { return };
            let Some(i) = index_of(&m) else { return };
            with_state(|st| {
                // 세대를 버려 늦게 오는 이벤트를 무시하고, .part 는 남아 다음에 이어 받는다.
                if let Some(pos) = st.jobs.iter().position(|(jm, _, _)| *jm == m) {
                    let (_, _, job) = st.jobs.remove(pos);
                    job.cancel();
                }
                st.rt[i] = Runtime::Idle;
                st.last_pct[i] = None;
            });
            refresh(&ui);
        }
    });
    ui.on_voice_dialog_confirm({
        let weak = ui.as_weak();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            match with_state(|st| st.pending.take()).flatten() {
                Some(Pending::Download(m)) => start_download(&ui, m),
                Some(Pending::Remove(m)) => remove_model(&ui, &m),
                None => {}
            }
        }
    });
    ui.on_voice_dialog_dismiss(|| {
        with_state(|st| st.pending = None);
    });
    ui.on_voice_models_refresh({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                refresh(&ui);
            }
        }
    });

    refresh(ui);
    // 이 컴퓨터의 GPU 조사 — 끝나면 권장 모델을 다시 계산한다(백그라운드, UI 를 막지 않음).
    let weak = ui.as_weak();
    unim_gui_common::voice_devices::probe_full_async(move |probe| {
        let _ = weak.upgrade_in_event_loop(move |ui| {
            // 설치본에 든 엔진을 알았다 — 없는 엔진의 모델을 엔진·모델 콤보에서 뺀다(고른 값은 그대로).
            if let Ok(mut g) = crate::VOICE_ENGINES_AVAILABLE.lock() {
                (*g).clone_from(&probe.engines);
            }
            let model = crate::voice_page::voice_model_from_ui(&ui);
            crate::voice_page::push_voice_engine_to_ui(&ui, crate::voice_page::voice_engine_from_index(ui.get_voice_engine_index()));
            crate::voice_page::push_voice_model_to_ui(&ui, &model);
            with_state(|st| st.probe = Some(probe));
            // 장치를 알게 됐으니 모델 옵션 콤보도 다시 채운다(자동이면 실제로 쓸 모델로).
            crate::voice_page::push_voice_opts_models(&ui, &model);
            refresh(&ui);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels() -> Labels {
        Labels {
            banner: "no model; {0} recommended".into(),
            fit_gpu: "GPU fit".into(),
            fit_cpu: "CPU fit".into(),
            fit_dysarthria: "dysarthria fit".into(),
            missing: "missing".into(),
            partial: "paused ({0}%)".into(),
            downloading: "{0}% · {1} / {2}".into(),
            verifying: "checking".into(),
            installed: "installed".into(),
            system: "system".into(),
            btn_download: "get".into(),
            btn_resume: "resume".into(),
            btn_retry: "retry".into(),
            btn_remove: "delete".into(),
            need_package: "need pkg".into(),
            consent_body: "body".into(),
            consent_model: "Model: {0} ({1})".into(),
            consent_source: "Source: Hugging Face · {0}".into(),
            consent_license: "License: {0}".into(),
            consent_size: "Size: {0}".into(),
            consent_dest: "To: {0}".into(),
            consent_note: "note".into(),
            err_http: "HTTP {0}".into(),
            err_no_space: "need {0}".into(),
            err_no_space_unknown: "no space".into(),
            err_network: "net".into(),
            err_other: "other {0}".into(),
            interrupted: "stopped".into(),
            ..Default::default()
        }
    }

    fn entry() -> &'static CatalogEntry {
        &CATALOG[1]
    }

    #[test]
    fn fill_replaces_positions() {
        assert_eq!(fill("{1}-{0}", &["a", "b"]), "b-a");
    }

    #[test]
    fn missing_row_offers_download() {
        let v = build_row(entry(), &InstallState::Missing, &Runtime::Idle, true, true, &labels());
        assert!(v.actions.download && !v.actions.remove && !v.actions.cancel);
        assert_eq!(v.download_label, "get");
        assert_eq!(v.status, "missing");
        assert!(v.recommended);
        assert!(v.detail.contains("MB") && v.detail.contains(entry().license));
    }

    #[test]
    fn read_only_without_package() {
        let v = build_row(entry(), &InstallState::Missing, &Runtime::Idle, false, false, &labels());
        assert!(!v.actions.download);
        let p = build_row(entry(), &InstallState::Partial(1), &Runtime::Idle, false, false, &labels());
        assert!(!p.actions.download && p.actions.remove);
    }

    #[test]
    fn partial_offers_resume_and_remove() {
        let half = entry().size / 2;
        let v = build_row(entry(), &InstallState::Partial(half), &Runtime::Idle, false, true, &labels());
        assert_eq!(v.status, "paused (50%)");
        assert_eq!(v.download_label, "resume");
        assert!(v.actions.download && v.actions.remove);
    }

    #[test]
    fn downloading_shows_progress_and_cancel_only() {
        let rt = Runtime::Downloading { done: entry().size / 4, total: entry().size };
        let v = build_row(entry(), &InstallState::Partial(0), &rt, false, true, &labels());
        assert!(v.bar.show && v.actions.cancel && !v.actions.download && !v.actions.remove);
        assert!((v.progress - 0.25).abs() < 1e-3);
        assert!(v.status.starts_with("25% · "));
        let unknown = Runtime::Downloading { done: 0, total: 0 };
        assert!(build_row(entry(), &InstallState::Missing, &unknown, false, true, &labels()).bar.indeterminate);
    }

    #[test]
    fn verifying_has_no_buttons() {
        let v = build_row(entry(), &InstallState::Partial(1), &Runtime::Verifying, false, true, &labels());
        assert!(v.bar.indeterminate && !v.actions.cancel && !v.actions.download && !v.actions.remove);
    }

    #[test]
    fn installed_states() {
        let u = build_row(entry(), &InstallState::InUserDir("/x".into()), &Runtime::Idle, false, true, &labels());
        assert!(u.actions.remove && !u.actions.download);
        let s = build_row(entry(), &InstallState::InSystemDir("/x".into()), &Runtime::Idle, false, true, &labels());
        assert!(!s.actions.remove && !s.actions.download && s.status == "system");
    }

    #[test]
    fn error_row_offers_retry() {
        let rt = Runtime::Error("boom".into());
        let v = build_row(entry(), &InstallState::Partial(1), &rt, false, true, &labels());
        assert!(v.status_error && v.actions.download && v.actions.remove);
        assert_eq!(v.download_label, "retry");
        assert_eq!(v.status, "boom");
    }

    #[test]
    fn error_codes_map_to_messages() {
        let l = labels();
        assert_eq!(error_message(&DlErrorCode::Network, "", &l), "net");
        assert_eq!(error_message(&DlErrorCode::Http(403), "", &l), "HTTP 403");
        assert_eq!(error_message(&DlErrorCode::NoSpace { need: 886_381_728, avail: 0 }, "", &l), "need 886 MB");
        assert_eq!(error_message(&DlErrorCode::Other("x".into()), "d", &l), "other x");
        assert_eq!(error_message(&DlErrorCode::UnknownModel, "d", &l), "other d");
    }

    #[test]
    fn banner_only_when_nothing_installed_and_idle() {
        let l = labels();
        assert_eq!(banner_text(false, true, false, "Nano", &l), "no model; Nano recommended");
        assert_eq!(banner_text(true, true, false, "Nano", &l), "");
        assert_eq!(banner_text(false, false, false, "Nano", &l), "");
        assert_eq!(banner_text(false, true, true, "Nano", &l), "");
    }

    #[test]
    fn consent_lists_every_required_fact() {
        let t = consent_text(entry(), "/home/u/.local/share/unim/models", &labels());
        for needle in [entry().title, entry().repo, entry().license, "MB", "/home/u/.local/share/unim/models", "note"] {
            assert!(t.contains(needle), "missing {needle}");
        }
    }
}
