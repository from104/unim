//! UNIM 설정 GUI (Slint, 크로스플랫폼 — Windows/Linux).
//!
//! 기원: Windows 에서 DLL 내부 Win32 모달 다이얼로그(`unim-tsf/src/settings_dialog.rs`)의
//! 호스트 메시지 펌프 충돌 문제를 피하기 위해 설정 UI 를 별도 프로세스로 분리했고
//! (구 unim-tsf-settings), platform/ 백엔드 분리로 Linux 에서도 동일 UI 를 쓴다.
//! 코어 `unim::config::Config` 와 blacklist/userdict yaml 을 그대로 공유한다.
//!
//! - 일반: 한글/영문 자판, 시작 모드, 모드 공유, 토글/한자 키, 자동 영문 전환
//! - 오타 교정: `AutoTypeFix` 방향·임계값·옵션
//! - 억제 단어: blacklist 조회/삭제 (변경 즉시 저장)
//! - 자동 교정 사전: `AutoTypeFix` userdict 추가/삭제 (변경 즉시 저장)
//! - 한자 사용자 사전: hanja-userdict.json 추가/수정/삭제 (쓰기마다 디스크에서 다시 읽고
//!   `(한글, 한자)` 쌍으로 대상을 찾는다. 2초 mtime 폴링으로 CLI·GTK 변경도 반영)
//
// GUI 전용 앱이므로 콘솔 창을 띄우지 않는다(무조건). debug 빌드에서도 빈
// 콘솔 창이 먼저 뜨지 않도록 cfg_attr 없이 항상 windows 서브시스템을 쓴다.
#![windows_subsystem = "windows"]

use std::cell::RefCell;
use std::rc::Rc;
use slint::{ModelRc, SharedString, StandardListViewItem, VecModel};
use unim::config::{
    english_layout_display_name, AutoTypeFixConfig, Config,
    ENGLISH_LAYOUT_BUILTINS,
};
use unim::hanja::{HanjaUserDict, HanjaUserEntry};
use unim::typefix_blacklist::Blacklist;
use unim::typefix_userdict::UserDictionary;

mod key_check;
mod persist;
mod layout_import;
mod layouts;
mod voice_page;
mod notify_page;
mod presets;
mod atf_page;
mod hanja_page;
mod general_page;
mod backend;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod translation_tests;

pub(crate) use key_check::{collect_invalid_keys, invalid_keys_status};
use persist::{SaveOutcome, persist_and_report, set_config_baseline};
pub(crate) use persist::persist_config;
use layouts::{build_layout_lists, build_layout_lists_from_pairs, collect_korean_profile_choices, is_noshift_layout, load_profile, push_moachigi_to_ui};
use voice_page::{probe_microphones, wire_voice};
pub(crate) use voice_page::VOICE_ENGINES_AVAILABLE;
use presets::{push_preset_state, wire_accessibility_preset};
use atf_page::{bl_commit, push_atf_to_ui, refresh_blacklist, refresh_userdict, ud_commit, wire_atf, wire_atf_quarantine, wire_blacklist, wire_userdict};
use hanja_page::{HanjaPage, HanjaSig, HanjaState, hanja_file_sig, hanja_load_for_write, hanja_refresh, start_hanja_poll, wire_hanja_edit, wire_hanja_form, wire_hanja_quarantine};
use general_page::{init_app_rule_model, init_compose_options, init_engine_values, init_rule_model, wire_app_rules, wire_auto_save, wire_korean_options, wire_rule_sets};
#[cfg(target_os = "linux")]
use backend::linux_korean_font_family;
pub(crate) use backend::init_slint_backend;

slint::include_modules!();

mod platform;

mod snippet_ui;

mod voice_probe;

#[cfg(any(target_os = "linux", windows))]
mod voice_models_ui;

mod wizard;

fn string_model(items: Vec<SharedString>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(items))
}

/// '넉넉한 타이밍' 프리셋이 지원 자판에 거는 모아치기 조합창(ms).
const RELAXED_CHORD_WINDOW_MS: u16 = 150;

/// 되돌리기 가능 시간(ms). 삭제·복원 직후 토스트의 남은 시간 표시와 [되돌리기] 단추 수명이
/// 같은 카운터(`toast-remaining-ms`)를 쓰고, 그 시작값이 이 상수다. 확인창·설명 문구의 "5초"와
/// 같아야 하며 시험(`undo_window_matches_slint_and_texts`)이 확인한다.
const UNDO_WINDOW_MS: i32 = 5000;

/// I6: 파괴적 삭제 직전 상태 스냅샷 1개. '되돌리기' 토스트에서 복원한다.
/// 최근 삭제 하나만 되돌릴 수 있도록 항상 최신 스냅샷으로 덮어쓴다.
enum DeleteSnapshot {
    Blacklist(Blacklist),
    Userdict(UserDictionary),
    /// 한자 사용자 사전에서 지운 항목 1개 + 원래 위치 + 삭제 직후 파일 서명. 되돌리기는 파일이
    /// 그대로면 원래 위치에, 바뀌었으면 맨 뒤에(완전히 같은 항목이 없을 때만) 끼운다.
    HanjaDict(HanjaUserEntry, usize, HanjaSig),
    /// 오타 교정 '기본값으로 복원' 직전의 `AutoTypeFix` 설정. 되돌리기 시 그대로
    /// 되돌려 사용자가 실수로 복원해도 이전 튜닝을 잃지 않게 한다(WCAG 3.3.4).
    AtfDefaults(AutoTypeFixConfig),
    /// 상용구 삭제 1건. 되돌리기는 `snippet_ui::undo_delete`.
    Snippet(snippet_ui::SnippetUndo),
}

/// 되돌리기 토스트: 마지막 삭제·복원 한 건을 되돌린다.
fn wire_undo(
    ui: &SettingsWindow,
    config: &Rc<RefCell<Config>>,
    blacklist: &Rc<RefCell<Blacklist>>,
    userdict: &Rc<RefCell<UserDictionary>>,
    delete_snapshot: &Rc<RefCell<Option<DeleteSnapshot>>>,
    hanja: &HanjaState,
    snippet_state: &snippet_ui::SnippetState,
) {
    // ── I6: 되돌리기(undo) — 마지막 삭제 스냅샷 복원 ──
    let ui_weak = ui.as_weak();
    let blacklist = blacklist.clone();
    let userdict = userdict.clone();
    let config = config.clone();
    let delete_snapshot = delete_snapshot.clone();
    let hanja = hanja.clone();
    let snippet_state = snippet_state.clone();
    ui.on_undo_restore(move || {
        let ui = ui_weak.unwrap();
        let tr = ui.global::<Tr>();
        ui.set_toast_visible(false);
        let snapshot = delete_snapshot.borrow_mut().take();
        match snapshot {
            Some(DeleteSnapshot::AtfDefaults(snap)) => {
                let mut cfg = config.borrow_mut();
                let prev = std::mem::replace(&mut cfg.engine.auto_typefix, snap);
                push_atf_to_ui(&ui, &cfg.engine.auto_typefix);
                if persist_and_report(&ui, &cfg, "undo_atf_defaults", tr.get_atf_undone())
                    == SaveOutcome::Failed
                {
                    // 되돌릴 값을 잃지 않게 스냅샷을 다시 넣고 토스트를 다시 띄운다.
                    let snap = std::mem::replace(&mut cfg.engine.auto_typefix, prev);
                    push_atf_to_ui(&ui, &cfg.engine.auto_typefix);
                    *delete_snapshot.borrow_mut() = Some(DeleteSnapshot::AtfDefaults(snap));
                    atf_page::show_undo_toast(&ui, tr.get_atf_restored());
                }
            }
            Some(DeleteSnapshot::Blacklist(snap)) => {
                let mut bl = blacklist.borrow_mut();
                if bl_commit(&ui, &mut bl, snap) {
                    ui.set_status_text(tr.get_delete_undone());
                }
            }
            Some(DeleteSnapshot::Userdict(snap)) => {
                let mut ud = userdict.borrow_mut();
                if ud_commit(&ui, &mut ud, snap) {
                    ui.set_status_text(tr.get_delete_undone());
                }
            }
            Some(DeleteSnapshot::HanjaDict(entry, pos, sig)) => {
                // 파일이 삭제 직후 그대로면 원래 위치에, 그 사이 바뀌었으면 맨 뒤에 끼운다.
                // 완전히 같은 항목이 이미 있으면 아무것도 하지 않는다.
                let unchanged = hanja_file_sig() == sig;
                if let Some(mut d) = hanja_load_for_write(&ui, &hanja) {
                    if d.entries.contains(&entry) {
                        hanja_refresh(&ui, &hanja);
                        ui.set_status_text(tr.get_delete_undone());
                    } else {
                        let at = if unchanged {
                            pos.min(d.entries.len())
                        } else {
                            d.entries.len()
                        };
                        d.entries.insert(at, entry);
                        match d.save_default() {
                            Ok(()) => {
                                hanja_refresh(&ui, &hanja);
                                ui.set_hanja_selected(i32::try_from(at).unwrap_or(i32::MAX));
                                ui.set_status_text(tr.get_delete_undone());
                            }
                            Err(e) => ui.set_status_text(
                                tr.invoke_save_failed(e.to_string().as_str().into()),
                            ),
                        }
                    }
                }
            }
            Some(DeleteSnapshot::Snippet(undo)) => {
                snippet_ui::undo_delete(&ui, &snippet_state, undo);
            }
            None => {}
        }
    });
}

/// 설정 창을 만들고 글꼴·번역·검색처럼 설정값과 무관한 준비를 마친다.
fn create_window() -> Result<SettingsWindow, Box<dyn std::error::Error>> {
    // GAP-first-05: 창 생성 실패(예: 렌더러/디스플레이 초기화 불가)를 그냥 `?` 로
    // 전파하면 autostart(`--first-run-if-needed`) 경로에서 "매 로그인마다 조용히 재시도
    // 실패" 가 되어 사용자가 원인을 알 방법이 없다. 실패 시 로그 위치를 남기고(가능하면
    // 데스크톱 알림) 계속 실패를 전파한다 — 성공 처리로 seen 을 찍지는 않는다(원인이
    // 고쳐질 수도 있으므로 재시도 자체는 막지 않음).
    let ui = match SettingsWindow::new() {
        Ok(ui) => ui,
        Err(e) => {
            platform::log_wizard_render_failure(&e.to_string());
            return Err(e.into());
        }
    };

    // Linux: 기본 폰트 property(맑은 고딕 = Windows 기본값)를 시스템에 실제 설치된
    // 한글 폰트로 교체한다. skia fontmgr 의 부재 패밀리 폴백이 fontconfig 치환과 다를 수
    // 있어 명시 지정이 안전한데, 특정 패밀리 하드코딩("Noto Sans CJK KR")은 미설치
    // 배포판에서 tofu(□) 위험이 있다. fontconfig(fc-match :lang=ko)로 실 설치 패밀리를
    // 질의하고, 실패 시에만 Noto 로 폴백한다. Windows 는 이 호출이 컴파일되지 않아 불변.
    #[cfg(target_os = "linux")]
    ui.set_ui_font_family(
        linux_korean_font_family()
            .unwrap_or_else(|| "Noto Sans CJK KR".to_string())
            .into(),
    );

    // OS UI 언어 추종: 한국어면 원문(index 0), 그 외에는 영어 번들 번역 선택.
    // select_bundled_translation 은 첫 컴포넌트 생성 이후에 호출해야 한다.
    // 빈 문자열("")은 index 0(=소스 한국어)로 특수 처리된다.
    let _ = slint::select_bundled_translation(if platform::ui_language_is_korean() { "" } else { "en" });

    // UX-SHARED-V02: 조합 트리거(`key:Ctrl+B` 등)는 Windows TSF 가 다중 키 조합을
    // 인식하지 못해 미지원(단일 키만 유효)이다. 안 되는 예시를 광고하지 않도록 Windows
    // 만 false — Linux 는 기본값(true)을 그대로 둔다(회귀 0).
    ui.global::<Tr>().set_combo_trigger_supported(!cfg!(target_os = "windows"));

    // 설정 항목 검색: Slint 문자열엔 substring 매칭 내장이 없어(1.12: to-lowercase 만)
    // 매칭을 Rust 순수 콜백으로 위임한다. 각 설정 행이 제목·설명을 넘겨 호출한다.
    ui.global::<Search>().on_matches(|query, title, description| {
        let q = query.as_str().trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        title.as_str().to_lowercase().contains(&q)
            || description.as_str().to_lowercase().contains(&q)
    });

    Ok(ui)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 상용구 등록 창: 설정 창의 단일 인스턴스 잠금·마법사 경로를 타지 않는다.
    if std::env::args().skip(1).any(|a| a == "--snippet-add") {
        return snippet_ui::run_add_window();
    }
    // autostart(--first-run-if-needed): 마법사 완료 기록(seen)이 있으면 창·싱글턴 락·
    // 알림 전부 없이 즉시 종료한다. acquire_singleton_or_foreground() 이전에 검사해
    // flock·notify 비용까지 없앤다 (매 로그인 마법사 재출현 방지). 비용 = 파일 read 1회.
    if wizard::autostart_should_exit_quietly() {
        return Ok(());
    }

    // 단일 인스턴스 가드: 이미 설정 창이 떠 있으면 그 창을 전면화하고 즉시 종료한다.
    // (중복 창이 뜨면 각자 저장해 마지막 창이 이전 변경을 덮어쓰는 문제를 차단.)
    if !platform::acquire_singleton_or_foreground() {
        return Ok(());
    }

    // Linux: AccessKit(AT-SPI)과 우리 D-Bus 코드가 같은 zbus 5 를 쓴다. AccessKit 스레드에는 tokio 런타임이
    // 없으므로 async-io 로, 우리 쪽은 tokio 런타임 안이라 tokio 로 돈다. zbus 가 연결마다 고르는 것은 5.19
    // 부터이고, 그 전 판에서는 창을 만들 때 "there is no reactor running" 패닉이 났다(Cargo.toml 의 하한 참조).

    init_slint_backend();

    let ui = create_window()?;

    let config = Rc::new(RefCell::new(Config::load_from_default_path()));
    // M-07(GAP-config-02): 세션 시작 시점 스냅샷을 고정 — persist_config 의
    // merge_ui_owned 가 "이 세션에서 사용자가 실제로 건드린 UI-소유 필드" 만 확정
    // 저장하고, 안 건드린 필드는 외부(CLI/DBus) 변경을 되돌리지 않게 한다.
    set_config_baseline(&config.borrow());
    let blacklist = Rc::new(RefCell::new(Blacklist::load_from_default_path()));
    let userdict = Rc::new(RefCell::new(UserDictionary::load_from_default_path()));
    // I6: 되돌리기용 스냅샷 1개(마지막 삭제만 복원 가능).
    let delete_snapshot: Rc<RefCell<Option<DeleteSnapshot>>> = Rc::new(RefCell::new(None));

    // 자판 목록 구성 (정규 이름은 저장 시 인덱스→이름 변환에 사용).
    let (kor_canon, kor_disp, kor_idx);
    let (eng_canon, eng_disp, eng_idx);
    {
        let cfg = config.borrow();
        // 한글 자판 목록 — 정적 4종 대신 ProfileRegistry 열거(내장 5종+사용자 프로필,
        // 안마태 등 모아치기 자판 포함). GTK 설정앱과 동일 소스. 현재값은 정규화된
        // effective_layout_name 으로 매칭한다(별칭 처리 포함).
        let kor_pairs = collect_korean_profile_choices();
        (kor_canon, kor_disp, kor_idx) =
            build_layout_lists_from_pairs(&cfg.engine.korean.effective_layout_name(), &kor_pairs);
        (eng_canon, eng_disp, eng_idx) = build_layout_lists(
            &cfg.engine.english.layout,
            ENGLISH_LAYOUT_BUILTINS,
            english_layout_display_name,
        );
    }
    let kor_canon: layouts::KoreanNames = Rc::new(RefCell::new(kor_canon));
    let eng_canon = Rc::new(eng_canon);

    let rule_model = init_rule_model(&ui, &config.borrow());
    let app_rule_model = init_app_rule_model(&ui, &config.borrow());

    // ── 초기값 주입 ──
    {
        let cfg = config.borrow();
        let e = &cfg.engine;

        ui.set_korean_layouts(string_model(kor_disp));
        ui.set_korean_layout_index(kor_idx);
        ui.set_english_layouts(string_model(eng_disp));
        ui.set_english_layout_index(eng_idx);

        init_compose_options(&ui, e);

        init_engine_values(&ui, e);

        // 접근성 추천 배지 + 모아치기 카드 초기 상태.
        ui.set_korean_noshift_selected(is_noshift_layout(&cfg));
        push_moachigi_to_ui(
            &ui,
            &cfg,
            load_profile(&cfg.engine.korean.effective_layout_name()).as_ref(),
        );
        push_preset_state(&ui, &cfg);
    }
    ui.set_toast_duration_ms(UNDO_WINDOW_MS);
    refresh_blacklist(&ui, &blacklist.borrow());
    refresh_userdict(&ui, &userdict.borrow());

    // ── 한자 사용자 사전: 상태·모델 준비 + 최초 읽기 ──
    let hanja_model: Rc<VecModel<StandardListViewItem>> = Rc::new(VecModel::default());
    ui.set_hanja_model(ModelRc::from(hanja_model.clone()));
    let hanja: HanjaState = Rc::new(RefCell::new(HanjaPage {
        dict: HanjaUserDict::default(),
        editing: None,
        sig: None,
        model: hanja_model,
    }));
    hanja_refresh(&ui, &hanja);

    // ── 상용구: 설정·목록·가져오기·내보내기 배선(+ 2초 mtime 폴링 타이머) ──
    let (snippet_state, snippet_timer) = snippet_ui::wire(&ui, &config, &delete_snapshot);

    wire_auto_save(&ui, &config, &kor_canon, &eng_canon, &rule_model);
    layout_import::wire(&ui, &config, &kor_canon, &rule_model);
    wire_rule_sets(&ui, &config, &rule_model);
    wire_app_rules(&ui, &config, &app_rule_model);
    wire_atf(&ui, &config, &delete_snapshot);
    wire_korean_options(&ui, &config);
    wire_accessibility_preset(&ui, &config, &kor_canon, &eng_canon, &rule_model);

    // ── 닫기 ──
    {
        let ui_weak = ui.as_weak();
        ui.on_close_clicked(move || {
            let _ = ui_weak.unwrap().window().hide();
        });
    }

    // ── 도움말 — 동봉된 오프라인 매뉴얼을 기본 브라우저로 연다 ──
    // 경로 해석(플랫폼별 설치 위치)·언어 선택(UI 언어 추종)·실패 안내는 백엔드 몫이라
    // 여기는 위임만 한다. UI 는 플랫폼을 모른다.
    ui.on_open_help(platform::open_help);
    ui.set_app_version(env!("CARGO_PKG_VERSION").into());

    wire_blacklist(&ui, &blacklist, &delete_snapshot);
    wire_userdict(&ui, &userdict, &delete_snapshot);
    wire_hanja_form(&ui, &hanja);
    wire_hanja_edit(&ui, &hanja, &delete_snapshot);
    wire_hanja_quarantine(&ui, &hanja);
    wire_atf_quarantine(&ui, &blacklist, &userdict);

    // ── 한자 사용자 사전: 2초 mtime 폴링 — CLI·GTK 앱이 바꾼 내용을 반영 ──
    let hanja_timer = start_hanja_poll(&ui, &hanja);

    wire_undo(&ui, &config, &blacklist, &userdict, &delete_snapshot, &hanja, &snippet_state);

    // ── 설치 마법사(--first-run / --whats-new) 배선 ──
    // 인자가 없으면 통째로 건너뛰고 기존 일반 설정 모드로 동작(무회귀).
    wizard::wire(&ui, &config);

    wire_voice(&ui);
    // 음성 모델 파일 받기·지우기 구역(동의 후에만 받는다) — 행·배너·콜백 배선.
    #[cfg(any(target_os = "linux", windows))]
    voice_models_ui::wire(&ui);
    #[cfg(any(target_os = "linux", windows))]
    probe_microphones(&ui);
    ui.run()?;
    // 트리거 칸에 포커스를 둔 채 창을 닫으면 focus-left 가 오지 않는다.
    snippet_ui::commit_trigger(&ui, &config, true);
    drop(hanja_timer);
    drop(snippet_timer);
    Ok(())
}

/// 번들 번역 문맥 보정(`tr_context.rs`) 회귀 시험.
#[cfg(test)]
#[path = "../tr_context.rs"]
mod tr_context;
