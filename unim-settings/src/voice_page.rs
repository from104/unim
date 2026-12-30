//! 음성 입력 쪽 화면

use super::{SettingsWindow, Tr};
use slint::{ComponentHandle, SharedString};
use super::{string_model, voice_models_ui, voice_probe};

/// 이 컴퓨터 GPU 조사 결과 — 로더(`push_voice_backend_to_ui`)가 다시 불려도 이름·잠금이 유지되게 보관한다.
static GPU_PROBE: std::sync::Mutex<Option<voice_probe::GpuProbe>> =
    std::sync::Mutex::new(None);

/// `engine.voice.backend` → 연산 장치 콤보(순서: 자동/GPU/CPU). GPU 이름·잠금은 조사 결과를 따른다.
pub(super) fn push_voice_backend_to_ui(ui: &SettingsWindow, backend: unim::config::VoiceBackend) {
    use unim::config::VoiceBackend;
    let tr = ui.global::<Tr>();
    let probe = GPU_PROBE.lock().ok().and_then(|g| g.clone());
    let gpu_label = match probe.as_ref().and_then(|p| p.first_name()) {
        Some(name) => format!("{} ({})", tr.get_voice_backend_gpu(), name).into(),
        None => tr.get_voice_backend_gpu(),
    };
    ui.set_voice_backend_options(string_model(vec![
        tr.get_voice_backend_auto(),
        gpu_label,
        tr.get_voice_backend_cpu(),
    ]));
    ui.set_voice_backend_index(match backend {
        VoiceBackend::Auto => 0,
        VoiceBackend::Gpu => 1,
        VoiceBackend::Cpu => 2,
    });
    ui.set_voice_backend_locked(probe.is_some_and(|p| p.blocks_setting()));
}

/// 설치된 unim-voice 에 든 인식 엔진(`--list-devices` 조사 결과). 조사 전·실패면 `None` — 아무것도
/// 숨기지 않는다. 조사가 끝나면 음성 모델 구역(`voice_models_ui`)이 채우고 엔진·모델 콤보를 다시 채운다.
pub(crate) static VOICE_ENGINES_AVAILABLE: std::sync::Mutex<Option<Vec<unim::config::VoiceEngine>>> =
    std::sync::Mutex::new(None);

/// 이 엔진을 지금 설치본에서 쓸 수 있는가(모르면 참).
fn voice_engine_available(e: unim::config::VoiceEngine) -> bool {
    VOICE_ENGINES_AVAILABLE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|v| v.contains(&e)))
        .unwrap_or(true)
}

/// 인식 모델 콤보에 올릴 모델 — 자동, 그 엔진의 카탈로그 모델(카탈로그 순서), 모델 폴더에 직접 넣은 파일.
/// 설치본에 없는 엔진(`available` 거짓)의 모델은 뺀다. 지금 설정된 모델이 목록에 없으면(파일이 사라짐
/// 등) 끝에 붙여 저장할 때 값이 바뀌지 않게 한다.
pub(super) fn voice_model_choices(
    engine: unim::config::VoiceEngine,
    local: &[unim::config::VoiceModel],
    current: &unim::config::VoiceModel,
    available: impl Fn(unim::config::VoiceEngine) -> bool,
) -> Vec<unim::config::VoiceModel> {
    use unim::config::{VoiceEngine, VoiceModel};
    use unim::voice_models::{catalog_for, model_engine};
    let mut v = vec![VoiceModel::Auto];
    v.extend(catalog_for(engine).filter(|e| available(e.engine)).map(|e| VoiceModel::catalog(e.id)));
    v.extend(
        local
            .iter()
            .filter(|m| engine == VoiceEngine::Auto || model_engine(m) == Some(engine))
            .filter(|m| model_engine(m).is_some_and(&available))
            .cloned(),
    );
    if !v.contains(current) {
        v.push(current.clone());
    }
    v
}

/// 인식 모델 콤보 한 칸의 이름.
fn voice_model_label(ui: &SettingsWindow, m: &unim::config::VoiceModel) -> slint::SharedString {
    use unim::config::VoiceModel;
    use unim::voice_models::{catalog_entry, Fit};
    let tr = ui.global::<Tr>();
    if m.is_auto() {
        // 엔진을 골랐으면 그 엔진 안에서의 자동이다 — 「GPU: Cohere 2.0 · CPU: Qwen3 0.6B」는 모든 엔진일 때만 맞다.
        return match voice_engine_from_index(ui.get_voice_engine_index()) {
            unim::config::VoiceEngine::Auto => tr.get_voice_model_auto(),
            _ => tr.get_voice_model_auto_engine(),
        };
    }
    if *m == VoiceModel::CohereTranscribe2 {
        return tr.get_voice_model_cohere2();
    }
    if *m == VoiceModel::CohereTranscribe2Nano {
        return tr.get_voice_model_cohere();
    }
    if let Some(e) = catalog_entry(m) {
        let fit = match e.fit {
            Fit::Gpu => tr.get_voice_model_fit_gpu(),
            Fit::Cpu => tr.get_voice_model_fit_cpu(),
            Fit::Dysarthria => tr.get_voice_model_fit_dysarthria(),
        };
        return format!("{} ({fit})", e.title).into();
    }
    match m.local_file() {
        Some(f) => tr.get_voice_model_local().replace("{0}", f).into(),
        None => m.as_str().into(),
    }
}

/// `engine.voice.engine` → 인식 엔진 콤보(순서: `selectable_engines`, 첫 칸 자동). 고를 모델이 없는 엔진은
/// 빠지고, 그런 엔진이 설정돼 있으면 자동 칸을 가리킨다(저장하면 자동이 된다).
pub(super) fn push_voice_engine_to_ui(ui: &SettingsWindow, engine: unim::config::VoiceEngine) {
    let tr = ui.global::<Tr>();
    let engines = unim::voice_models::selectable_engines();
    let labels: Vec<slint::SharedString> = engines
        .iter()
        .map(|e| match unim::voice_models::engine_info(*e) {
            Some(i) if voice_engine_available(*e) => i.title.into(),
            Some(i) => tr.get_voice_engine_missing().replace("{0}", i.title).into(),
            None => tr.get_voice_engine_auto(),
        })
        .collect();
    ui.set_voice_engine_options(string_model(labels));
    ui.set_voice_engine_index(i32::try_from(engines.iter().position(|e| *e == engine).unwrap_or(0)).unwrap_or(i32::MAX));
}

/// 인식 엔진 콤보 인덱스 → 설정 값.
pub(super) fn voice_engine_from_index(i: i32) -> unim::config::VoiceEngine {
    usize::try_from(i)
        .ok()
        .and_then(|i| unim::voice_models::selectable_engines().get(i).copied())
        .unwrap_or_default()
}

/// `engine.voice.model` → 인식 모델 콤보(엔진 콤보가 고른 엔진의 모델). 이름과 id 를 함께 채운다.
pub(super) fn push_voice_model_to_ui(ui: &SettingsWindow, model: &unim::config::VoiceModel) {
    let engine = voice_engine_from_index(ui.get_voice_engine_index());
    let local: Vec<_> = unim::voice_models::local_models(&unim::voice_models::search_dirs())
        .into_iter()
        .map(|(m, _)| m)
        .collect();
    let choices = voice_model_choices(engine, &local, model, voice_engine_available);
    let labels: Vec<slint::SharedString> = choices.iter().map(|m| voice_model_label(ui, m)).collect();
    let ids: Vec<slint::SharedString> = choices.iter().map(|m| m.as_str().into()).collect();
    ui.set_voice_model_options(string_model(labels));
    ui.set_voice_model_ids(string_model(ids));
    ui.set_voice_model_index(i32::try_from(choices.iter().position(|m| m == model).unwrap_or(0)).unwrap_or(i32::MAX));
}

/// 인식 모델 콤보 → 설정 값(`voice-model-ids` 의 그 칸). 알 수 없으면 자동.
pub(super) fn voice_model_from_ui(ui: &SettingsWindow) -> unim::config::VoiceModel {
    use slint::Model;
    let i = ui.get_voice_model_index();
    usize::try_from(i)
        .ok()
        .and_then(|i| ui.get_voice_model_ids().row_data(i))
        .and_then(|id| unim::config::VoiceModel::parse(id.as_str()))
        .unwrap_or_default()
}

/// 엔진을 바꿨다 — 모델 콤보를 그 엔진의 모델로 다시 채운다. 고른 모델이 새 목록에 없으면 자동.
fn on_voice_engine_changed(ui: &SettingsWindow) {
    let current = voice_model_from_ui(ui);
    let engine = voice_engine_from_index(ui.get_voice_engine_index());
    push_voice_model_to_ui(ui, &unim::voice_models::model_for_engine(engine, &current));
}

/// 모델별 옵션 상태. 화면에는 한 모델의 옵션만 보이므로 나머지 모델의 값은 여기 둔다.
#[derive(Default)]
struct VoiceOpts {
    pub(super) map: std::collections::BTreeMap<String, unim::config::VoiceModelOptions>,
    /// 지금 화면에 보이는 모델의 옵션 키와 그 모델이 고를 수 있는 언어(콤보 순서).
    pub(super) shown: Option<(String, Vec<unim::config::VoiceLanguage>)>,
    /// 음성 키워드(모든 모델이 함께 쓴다)
    keywords: Vec<String>,
}

thread_local! {
    static VOICE_OPTS: std::cell::RefCell<VoiceOpts> = std::cell::RefCell::new(VoiceOpts::default());
}

/// 모델이 고를 수 있는 언어(콤보 순서: 한국어 · 영어 · 자동 판별).
fn voice_opt_langs(caps: unim::voice_models::OptionCaps) -> Vec<unim::config::VoiceLanguage> {
    use unim::config::VoiceLanguage;
    let mut v = vec![VoiceLanguage::Ko];
    if caps.english {
        v.push(VoiceLanguage::En);
    }
    if caps.auto_language {
        v.push(VoiceLanguage::Auto);
    }
    v
}

fn punct_to_index(p: unim::config::Punctuation) -> i32 {
    use unim::config::Punctuation;
    match p {
        Punctuation::Keep => 0,
        Punctuation::StripEnd => 1,
        Punctuation::StripAll => 2,
    }
}

fn punct_from_index(i: i32) -> unim::config::Punctuation {
    use unim::config::Punctuation;
    match i {
        1 => Punctuation::StripEnd,
        2 => Punctuation::StripAll,
        _ => Punctuation::Keep,
    }
}

fn itn_to_index(v: Option<bool>) -> i32 {
    match v {
        None => 0,
        Some(true) => 1,
        Some(false) => 2,
    }
}

fn itn_from_index(i: i32) -> Option<bool> {
    match i {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// 화면의 옵션 값을 상태로 옮긴다(보이는 모델의 것만). 모델이 못 하는 값은 기본값으로 둔다.
fn voice_opts_store(ui: &SettingsWindow) {
    VOICE_OPTS.with(|st| {
        let mut st = st.borrow_mut();
        let Some((key, langs)) = st.shown.clone() else { return };
        let caps = unim::config::VoiceModel::parse(&key)
            .and_then(|m| unim::voice_models::option_caps(&m))
            .unwrap_or(unim::voice_models::OptionCaps::KO_ONLY);
        let o = unim::config::VoiceModelOptions {
            punctuation: punct_from_index(ui.get_voice_opt_punct_index()),
            language: usize::try_from(ui.get_voice_opt_lang_index())
                .ok()
                .and_then(|i| langs.get(i).copied())
                .unwrap_or_default(),
            itn: if caps.itn { itn_from_index(ui.get_voice_opt_itn_index()) } else { None },
            keywords: (caps.keywords && !ui.get_voice_opt_keywords()).then_some(false),
        };
        let mut o = o;
        // 설정 파일에 손으로 적은, 이 모델이 고를 수 없는 언어는 화면이 한국어(첫 칸)로 보일 뿐이다 — 사용자가
        // 언어 콤보를 건드리지 않았으면 원래 값을 지킨다.
        if let Some(old) = st.map.get(&key)
            && !langs.contains(&old.language) && o.language == unim::config::VoiceLanguage::Ko {
                o.language = old.language;
            }
        if o.is_default() {
            st.map.remove(&key);
        } else {
            st.map.insert(key, o);
        }
    });
}

/// 옵션 콤보가 고른 모델의 값을 화면에 보인다.
fn voice_opts_show(ui: &SettingsWindow) {
    use slint::Model;
    let key = usize::try_from(ui.get_voice_opt_model_index())
        .ok()
        .and_then(|i| ui.get_voice_opt_ids().row_data(i))
        .map(|s| s.to_string());
    let Some(key) = key else {
        VOICE_OPTS.with(|st| st.borrow_mut().shown = None);
        ui.set_voice_opt_langs(string_model(Vec::new()));
        ui.set_voice_opt_itn_available(false);
        ui.set_voice_opt_keywords_available(false);
        return;
    };
    let caps = unim::config::VoiceModel::parse(&key)
        .and_then(|m| unim::voice_models::option_caps(&m))
        .unwrap_or(unim::voice_models::OptionCaps::KO_ONLY);
    let langs = voice_opt_langs(caps);
    let o = VOICE_OPTS.with(|st| st.borrow().map.get(&key).cloned().unwrap_or_default());
    let tr = ui.global::<Tr>();
    let labels: Vec<SharedString> = langs
        .iter()
        .map(|l| match l {
            unim::config::VoiceLanguage::Ko => tr.get_voice_opt_lang_ko(),
            unim::config::VoiceLanguage::En => tr.get_voice_opt_lang_en(),
            unim::config::VoiceLanguage::Auto => tr.get_voice_opt_lang_auto(),
        })
        .collect();
    ui.set_voice_opt_langs(string_model(labels));
    ui.set_voice_opt_lang_index(i32::try_from(langs.iter().position(|l| *l == o.language).unwrap_or(0)).unwrap_or(i32::MAX));
    ui.set_voice_opt_punct_index(punct_to_index(o.punctuation));
    ui.set_voice_opt_itn_available(caps.itn);
    ui.set_voice_opt_itn_index(itn_to_index(o.itn));
    ui.set_voice_opt_keywords_available(caps.keywords);
    ui.set_voice_opt_keywords(o.keywords_on());
    VOICE_OPTS.with(|st| st.borrow_mut().shown = Some((key, langs)));
}

/// 옵션 콤보의 모델 목록을 채우고 `prefer` 를 고른다(자동이면 서비스가 실제로 쓸 모델). 목록은 인식 모델 콤보와 같은
/// 모델에서 자동을 뺀 것이다.
pub(super) fn push_voice_opts_models(ui: &SettingsWindow, prefer: &unim::config::VoiceModel) {
    use slint::Model;
    voice_opts_store(ui);
    let ids = ui.get_voice_model_ids();
    let labels = ui.get_voice_model_options();
    let mut opt_ids = Vec::new();
    let mut opt_labels = Vec::new();
    for i in 0..ids.row_count() {
        let (Some(id), Some(label)) = (ids.row_data(i), labels.row_data(i)) else { continue };
        if unim::config::VoiceModel::parse(&id).is_some_and(|m| !m.is_auto()) {
            opt_ids.push(id);
            opt_labels.push(label);
        }
    }
    #[cfg(any(target_os = "linux", windows))]
    let rec = || voice_models_ui::auto_pick_here(ui);
    #[cfg(not(any(target_os = "linux", windows)))]
    let rec = || unim::voice_models::recommended_for(false, voice_engine_from_index(ui.get_voice_engine_index()));
    let want = if prefer.is_auto() { rec() } else { prefer.clone() };
    let idx = opt_ids.iter().position(|id| id.as_str() == want.as_str()).unwrap_or(0);
    ui.set_voice_opt_ids(string_model(opt_ids));
    ui.set_voice_opt_models(string_model(opt_labels));
    ui.set_voice_opt_model_index(i32::try_from(idx).unwrap_or(i32::MAX));
    voice_opts_show(ui);
    push_keyword_note(ui);
}

/// 키워드 목록을 화면에 채운다.
fn push_keywords(ui: &SettingsWindow) {
    let words = VOICE_OPTS.with(|st| st.borrow().keywords.clone());
    let items: Vec<slint::StandardListViewItem> =
        words.iter().map(|k| slint::StandardListViewItem::from(SharedString::from(k.as_str()))).collect();
    let last = i32::try_from(items.len()).unwrap_or(i32::MAX) - 1;
    ui.set_voice_keyword_rows(slint::ModelRc::new(slint::VecModel::from(items)));
    // 지운 자리(또는 마지막 줄)에 선택을 남긴다. 비면 -1.
    ui.set_voice_keyword_selected(ui.get_voice_keyword_selected().min(last));
}

/// 지금 받아쓸 모델에 키워드가 들어가지 않으면 그 까닭을 카드에 보인다.
pub(super) fn push_keyword_note(ui: &SettingsWindow) {
    let tr = ui.global::<Tr>();
    let mut m = voice_model_from_ui(ui);
    if m.is_auto() {
        #[cfg(any(target_os = "linux", windows))]
        {
            m = voice_models_ui::auto_pick_here(ui);
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            m = unim::voice_models::recommended_for(false, voice_engine_from_index(ui.get_voice_engine_index()));
        }
    }
    let supported = unim::voice_models::option_caps(&m).is_some_and(|c| c.keywords);
    let name = unim::voice_models::catalog_entry(&m).map_or_else(|| m.as_str().to_string(), |e| e.title.to_string());
    let on = VOICE_OPTS.with(|st| st.borrow().map.get(m.as_str()).is_none_or(unim::config::VoiceModelOptions::keywords_on));
    ui.set_voice_keyword_note(match (supported, on) {
        (false, _) => tr.get_voice_kw_unsupported().replace("{0}", &name).into(),
        (true, false) => tr.get_voice_kw_off().replace("{0}", &name).into(),
        (true, true) => SharedString::new(),
    });
}

/// 키워드 칸의 글을 목록에 더한다. 저장은 부른 쪽이 한다. 바뀐 것이 없으면 `false`.
fn add_keyword(ui: &SettingsWindow) -> bool {
    use unim::voice_models::keywords::{MAX_KEYWORDS, add_keywords, split_keywords};
    let tr = ui.global::<Tr>();
    let r = VOICE_OPTS.with(|st| add_keywords(&mut st.borrow_mut().keywords, &ui.get_voice_keyword_new()));
    ui.set_voice_keyword_error(if r.over > 0 {
        tr.get_voice_kw_full().replace("{0}", &MAX_KEYWORDS.to_string()).into()
    } else if !r.rejected.is_empty() {
        tr.get_voice_kw_rejected().replace("{0}", &r.rejected.join(", ")).into()
    } else if r.added == 0 && split_keywords(&ui.get_voice_keyword_new()).next().is_some() {
        tr.get_voice_kw_dup()
    } else {
        SharedString::new()
    });
    if r.added > 0 {
        // 못 넣은 낱말만 칸에 남겨 고쳐 쓰게 한다.
        ui.set_voice_keyword_new(if r.over > 0 { ui.get_voice_keyword_new() } else { r.rejected.join(", ").into() });
        push_keywords(ui);
    }
    r.added > 0
}

/// 설정 파일의 모델 옵션을 상태로 들이고 화면을 채운다.
pub(super) fn load_voice_opts(ui: &SettingsWindow, v: &unim::config::VoiceConfig) {
    VOICE_OPTS.with(|st| {
        let mut st = st.borrow_mut();
        st.map = v.model_options.clone();
        st.keywords.clone_from(&v.keywords);
        st.shown = None;
    });
    push_keywords(ui);
    push_voice_opts_models(ui, &v.model);
}

/// 저장에 실패한 뒤 음성 카드의 스위치·콤보를 `v` 값으로 되돌린다. 단축키 글 칸은 건드리지 않는다.
pub(super) fn revert_voice_to_ui(ui: &SettingsWindow, v: &unim::config::VoiceConfig) {
    // 옵션만 바꾸다 실패했으면 보던 모델의 옵션을 계속 보인다.
    let shown = VOICE_OPTS
        .with(|st| st.borrow().shown.as_ref().map(|(key, _)| key.clone()))
        .and_then(|key| unim::config::VoiceModel::parse(&key))
        .filter(|_| {
            // 엔진·장치·모델을 바꾸다 실패했으면 보던 옵션도 새 값을 따라간 것이라 버린다.
            voice_model_from_ui(ui) == v.model
                && voice_engine_from_index(ui.get_voice_engine_index())
                    == unim::voice_models::engine_for_model(v.engine, &v.model)
                && voice_backend_from_index(ui.get_voice_backend_index()) == v.backend
        });
    push_voice_backend_to_ui(ui, v.backend);
    push_voice_engine_to_ui(ui, unim::voice_models::engine_for_model(v.engine, &v.model));
    push_voice_model_to_ui(ui, &v.model);
    load_voice_opts(ui, v);
    if let Some(m) = shown {
        push_voice_opts_models(ui, &m);
    }
    ui.set_voice_bar_visible(v.bar_visible);
    ui.set_voice_beep(v.beep);
    ui.set_voice_key_interrupt_index(voice_key_interrupt_to_index(v.key_interrupt));
    push_voice_microphone_to_ui(ui, &v.microphone);
}

/// 화면 값을 상태에 넣고 설정에 옮긴다.
pub(super) fn save_voice_opts(ui: &SettingsWindow, v: &mut unim::config::VoiceConfig) {
    voice_opts_store(ui);
    VOICE_OPTS.with(|st| {
        let st = st.borrow();
        v.model_options = st.map.clone();
        v.keywords.clone_from(&st.keywords);
    });
    push_keyword_note(ui);
}

/// 마이크 조사 결과 — 목록(이름, 0 번 = 시스템 기본 = 빈 문자열). 콤보 번호 → 저장할 이름 변환에 쓴다.
static MIC_NAMES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// pactl 조사로 얻은 마이크 목록(조사 전에는 비어 있다).
static MIC_DEVICES: std::sync::Mutex<Vec<voice_probe::AudioSource>> =
    std::sync::Mutex::new(Vec::new());

/// `engine.voice.microphone` → 마이크 콤보. 목록은 조사 결과(`MIC_DEVICES`)를 쓰고, 조사 전·실패 때는
/// "시스템 기본" + 저장된 값만 보인다(값을 잃지 않는다).
pub(super) fn push_voice_microphone_to_ui(ui: &SettingsWindow, saved: &str) {
    use voice_probe::mic_choices;
    let tr = ui.global::<Tr>();
    let devices = MIC_DEVICES.lock().map(|g| g.clone()).unwrap_or_default();
    let missing = if saved.is_empty() {
        String::new()
    } else {
        format!("{} {}", saved, tr.get_voice_microphone_missing())
    };
    let c = mic_choices(&devices, saved, tr.get_voice_microphone_default().as_str(), &missing);
    // 조사 전(목록 비어 있음)에 저장값이 없으면 "기본" 한 항목뿐이다 — mic_choices 가 이미 그렇게 만든다.
    if let Ok(mut g) = MIC_NAMES.lock() {
        (*g).clone_from(&c.names);
    }
    ui.set_voice_microphone_options(string_model(c.labels.iter().map(|s| s.as_str().into()).collect()));
    ui.set_voice_microphone_index(i32::try_from(c.selected).unwrap_or(i32::MAX));
}

/// 마이크 콤보 번호 → 저장할 장치 이름 (범위 밖·미조사는 `fallback` 그대로).
pub(super) fn voice_microphone_from_index(i: i32, fallback: &str) -> String {
    MIC_NAMES
        .lock()
        .ok()
        .and_then(|g| usize::try_from(i).ok().and_then(|i| g.get(i).cloned()))
        .unwrap_or_else(|| fallback.to_string())
}

/// 음성 중 키 입력 콤보 인덱스(0=멈춤 1=계속 듣기) ↔ 설정 값.
pub(super) fn voice_key_interrupt_from_index(i: i32) -> unim::config::VoiceKeyInterrupt {
    use unim::config::VoiceKeyInterrupt;
    if i == 1 {
        VoiceKeyInterrupt::Continue
    } else {
        VoiceKeyInterrupt::Stop
    }
}

pub(super) fn voice_key_interrupt_to_index(k: unim::config::VoiceKeyInterrupt) -> i32 {
    i32::from(k == unim::config::VoiceKeyInterrupt::Continue)
}

/// 연산 장치 콤보 인덱스 → 설정 값.
pub(super) fn voice_backend_from_index(i: i32) -> unim::config::VoiceBackend {
    use unim::config::VoiceBackend;
    match i {
        1 => VoiceBackend::Gpu,
        2 => VoiceBackend::Cpu,
        _ => VoiceBackend::Auto,
    }
}

/// 음성 입력 카드의 장치 조사와 엔진·모델 옵션 콜백을 잇는다.
pub(super) fn wire_voice(ui: &SettingsWindow) {
    // 이 컴퓨터의 GPU 조사(Linux 음성 입력 카드) — 백그라운드로 돌려 UI 를 막지 않고, 결과가 오면
    // 연산 장치 콤보에 GPU 이름을 붙이거나(없음이 확인되면) 잠근다. 저장된 값은 건드리지 않는다.
    #[cfg(any(target_os = "linux", windows))]
    {
        let ui_weak = ui.as_weak();
        unim_gui_common::voice_devices::probe_async(move |probe| {
            if let Ok(mut g) = GPU_PROBE.lock() {
                *g = Some(probe);
            }
            let _ = ui_weak.upgrade_in_event_loop(|ui| {
                let current = voice_backend_from_index(ui.get_voice_backend_index());
                push_voice_backend_to_ui(&ui, current);
            });
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_voice_engine_changed(move || {
            if let Some(ui) = weak.upgrade() {
                on_voice_engine_changed(&ui);
                push_voice_opts_models(&ui, &voice_model_from_ui(&ui));
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_voice_opt_model_changed(move || {
            if let Some(ui) = weak.upgrade() {
                voice_opts_store(&ui);
                voice_opts_show(&ui);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_voice_keyword_add(move || {
            if let Some(ui) = weak.upgrade()
                && add_keyword(&ui)
            {
                ui.invoke_auto_save();
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_voice_keyword_remove(move |i| {
            let (Some(ui), Ok(i)) = (weak.upgrade(), usize::try_from(i)) else { return };
            let removed = VOICE_OPTS.with(|st| {
                let k = &mut st.borrow_mut().keywords;
                (i < k.len()).then(|| k.remove(i)).is_some()
            });
            if removed {
                ui.set_voice_keyword_error(SharedString::new());
                push_keywords(&ui);
                ui.invoke_auto_save();
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_voice_opt_follow_model(move || {
            if let Some(ui) = weak.upgrade() {
                push_voice_opts_models(&ui, &voice_model_from_ui(&ui));
            }
        });
    }
}

/// 마이크 목록을 백그라운드로 조사해 콤보를 채운다.
#[cfg(any(target_os = "linux", windows))]
pub(super) fn probe_microphones(ui: &SettingsWindow) {
    // 마이크 목록 조사(Linux pactl 2초 제한 / Windows unim-voice --list-mics) — 백그라운드로 돌려 UI 를 막지 않는다. 결과가 오면 콤보를 다시 채운다.
    #[cfg(windows)]
    {
        // Windows: `unim-voice --list-mics`(id<TAB>이름<TAB>기본) — 저장값은 장치 ID, 시스템 기본 = 빈 값.
        let ui_weak = ui.as_weak();
        unim_gui_common::voice_devices::list_mics_async(move |mics| {
            if mics.is_empty() {
                return; // 목록을 못 얻음 — 저장된 값만 둔다
            }
            let devices: Vec<voice_probe::AudioSource> = mics
                .into_iter()
                .map(|m| voice_probe::AudioSource {
                    name: m.id,
                    description: m.name,
                })
                .collect();
            if let Ok(mut g) = MIC_DEVICES.lock() {
                *g = devices;
            }
            let _ = ui_weak.upgrade_in_event_loop(|ui| {
                let current = voice_microphone_from_index(ui.get_voice_microphone_index(), "");
                push_voice_microphone_to_ui(&ui, &current);
            });
        });
    }
    #[cfg(target_os = "linux")]
    {
        let ui_weak = ui.as_weak();
        unim_gui_common::audio_devices::run_async(
            unim_gui_common::audio_devices::list_sources,
            move |devices| {
                if devices.is_empty() {
                    return; // 목록을 못 얻음 — 저장된 값만 둔다
                }
                if let Ok(mut g) = MIC_DEVICES.lock() {
                    *g = devices;
                }
                let _ = ui_weak.upgrade_in_event_loop(|ui| {
                    // 현재 콤보 선택(사용자가 조사 중에 바꿨을 수도 있다)을 이름으로 바꿔 유지한다.
                    let current =
                        voice_microphone_from_index(ui.get_voice_microphone_index(), "");
                    push_voice_microphone_to_ui(&ui, &current);
                });
            },
        );
    }
}
