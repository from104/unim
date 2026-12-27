//! 자판 목록과 규칙 세트·모아치기

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use super::{LayoutRow, RuleSetItem, SettingsWindow, Tr};
use slint::{ComponentHandle, SharedString};
use unim::config::{
    Config, UnpackLoneDouble, KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT,
};
use unim::keystroke::profile::builtin::BUILTIN_NAMES;
use unim::keystroke::profile::{resolve_inherits, LayoutProfile, ProfileRegistry};
use unim_keymap_common::category::{LayoutCategory, layout_category};

/// 「한글 자판」 목록의 정규 이름(콤보 인덱스 → 이름). 파일에서 자판을 추가하면 다시 만든다.
pub(super) type KoreanNames = Rc<RefCell<Vec<String>>>;

/// 내장 자판 목록 + 현재값 → (정규 이름 Vec, 표시용 Vec, 선택 인덱스).
/// 현재값이 내장이 아니면(사용자 프로필) 목록 맨 앞에 보존한다.
pub(super) fn build_layout_lists(
    current: &str,
    builtins: &[&str],
    disp: fn(&str) -> &'static str,
) -> (Vec<String>, Vec<SharedString>, i32) {
    let mut canon: Vec<String> = builtins.iter().map(std::string::ToString::to_string).collect();
    if !current.is_empty() && !canon.iter().any(|c| c == current) {
        canon.insert(0, current.to_string());
    }
    let display: Vec<SharedString> = canon
        .iter()
        .map(|c| {
            let d = disp(c);
            if d.is_empty() {
                SharedString::from(c.as_str())
            } else {
                SharedString::from(format!("{d} ({c})"))
            }
        })
        .collect();
    let index = i32::try_from(canon.iter().position(|c| c == current).unwrap_or(0)).unwrap_or(i32::MAX);
    (canon, display, index)
}

/// 「한글 자판」 목록의 한 자판.
#[derive(Debug, Clone)]
pub(super) struct KoreanLayout {
    /// 정규 이름(설정에 저장하는 값).
    pub(super) name: String,
    /// 보이는 이름: `친화명 (정규이름)`, 친화명이 없으면 이름만.
    pub(super) label: SharedString,
    /// 자판 파일을 읽지 못해 분류할 수 없으면 `None`.
    pub(super) category: Option<LayoutCategory>,
    /// 사용자 자판 폴더에서 온 자판.
    pub(super) user: bool,
}

/// 한글 자판을 분류 순서로 모은다. 분류 안에서는 내장 자판(정해 둔 차례)이 먼저, 사용자 자판이
/// 이름순으로 뒤에 온다.
///
/// 지금 쓰는 자판 `current` 가 레지스트리에 없으면(파일을 지웠거나 깨짐) 맨 앞에 남겨 두어,
/// 목록을 연 것만으로 설정이 바뀌지 않게 한다.
pub(super) fn collect_korean_layouts(current: &str, reg: &ProfileRegistry) -> Vec<KoreanLayout> {
    let builtin_order = |n: &str| BUILTIN_NAMES.iter().position(|b| *b == n).unwrap_or(usize::MAX);
    let mut out: Vec<KoreanLayout> = reg
        .list_names()
        .into_iter()
        .filter_map(|name| {
            let p = reg.find_raw(&name).filter(|p| p.language == "korean")?;
            let shown = p.metadata.display_name.as_ref().map(|d| d.resolve("ko").trim().to_string());
            let label = match shown {
                Some(d) if !d.is_empty() && d != name => format!("{d} ({name})").into(),
                _ => name.as_str().into(),
            };
            Some(KoreanLayout {
                category: Some(layout_category(&p, reg)),
                user: reg.is_user_override(&name),
                label,
                name,
            })
        })
        .collect();
    if !current.is_empty() && !out.iter().any(|l| l.name == current) {
        out.push(KoreanLayout { name: current.into(), label: current.into(), category: None, user: false });
    }
    out.sort_by(|a, b| {
        (a.category, a.user, builtin_order(&a.name), &a.label).cmp(&(b.category, b.user, builtin_order(&b.name), &b.label))
    });
    out
}

/// 자판이 이보다 많으면 지금 쓰는 자판의 분류만 펼친 채로 목록을 연다.
const OPEN_ALL_MAX: usize = 12;

/// 처음 열 때 분류를 펼쳐 둘지.
fn starts_open(list: &[KoreanLayout], current: Option<usize>, cat: LayoutCategory) -> bool {
    list.len() <= OPEN_ALL_MAX || current.and_then(|i| list.get(i)).and_then(|l| l.category) == Some(cat)
}

/// 목록에 그릴 줄. 분류 제목 줄 아래에 펼친 분류의 자판이 온다. `toggled` 는 사용자가 접거나 편 분류.
pub(super) fn layout_rows(
    list: &[KoreanLayout],
    current: Option<usize>,
    toggled: &HashMap<LayoutCategory, bool>,
    title: impl Fn(LayoutCategory) -> SharedString,
) -> Vec<LayoutRow> {
    let to_i32 = |n: usize| i32::try_from(n).unwrap_or(i32::MAX);
    let mut rows = Vec::new();
    let mut shown = None;
    let mut open = true;
    for (i, l) in list.iter().enumerate() {
        if let Some(cat) = l.category
            && shown != Some(cat)
        {
            shown = Some(cat);
            open = toggled.get(&cat).copied().unwrap_or_else(|| starts_open(list, current, cat));
            rows.push(LayoutRow {
                header: true,
                open,
                text: title(cat),
                count: to_i32(list.iter().filter(|x| x.category == Some(cat)).count()),
                index: to_i32(i),
                user: false,
            });
        }
        if open {
            rows.push(LayoutRow {
                header: false,
                open: false,
                text: l.label.clone(),
                count: 0,
                index: to_i32(i),
                user: l.user,
            });
        }
    }
    rows
}

/// 분류 제목 줄 `index`(그 분류 첫 자판의 자리)를 눌렀을 때 접힘을 뒤집는다.
pub(super) fn toggle_category(
    list: &[KoreanLayout],
    current: Option<usize>,
    index: usize,
    toggled: &mut HashMap<LayoutCategory, bool>,
) {
    if let Some(cat) = list.get(index).and_then(|l| l.category) {
        let now = toggled.get(&cat).copied().unwrap_or_else(|| starts_open(list, current, cat));
        toggled.insert(cat, !now);
    }
}

/// 분류의 보이는 이름.
pub(super) fn category_title(ui: &SettingsWindow, cat: LayoutCategory) -> SharedString {
    let tr = ui.global::<Tr>();
    match cat {
        LayoutCategory::Dubeol => tr.get_lc_dubeol(),
        LayoutCategory::Sebeol => tr.get_lc_sebeol(),
        LayoutCategory::Galma => tr.get_lc_galma(),
        LayoutCategory::Moachigi => tr.get_lc_moachigi(),
        LayoutCategory::Other => tr.get_lc_other(),
    }
}

/// 레지스트리에서 프로필을 찾아 inherits까지 해석한다. 실패 시 `None`.
pub(super) fn load_profile(name: &str) -> Option<LayoutProfile> {
    let reg = ProfileRegistry::new();
    let raw = reg.find_raw(name)?;
    resolve_inherits(&raw, &reg).ok()
}

/// 선택된 자판 프로필의 규칙 세트 → UI 항목 목록.
///
/// active 판정 (GTK `settings_dialog` 와 동일):
///   `config.active_rule_sets` Some(list) → 명시 override (빈 list = 모두 OFF)
///   None → 프로필의 `active_rule_sets` 또는 각 `rule_set.active`
pub(super) fn rule_set_items_for(cfg: &Config, profile: &LayoutProfile) -> Vec<RuleSetItem> {
    let config_active = &cfg.engine.korean.active_rule_sets;
    let profile_default = profile.active_rule_sets.as_ref();
    profile
        .rule_sets
        .iter()
        .map(|(name, rs)| {
            let label = rs
                .description
                .as_ref()
                .map(|d| d.resolve("ko").to_string())
                .unwrap_or_default();
            let active = match config_active {
                Some(list) => list.contains(name),
                None => match profile_default {
                    Some(list) => list.contains(name),
                    None => rs.active,
                },
            };
            RuleSetItem {
                name: name.as_str().into(),
                label: label.into(),
                active,
            }
        })
        .collect()
}

/// 유효 활성 `chord_window_ms` 판정 — `Some(10..=200)` 만 "모아치기 켜짐".
/// `None`(미설정)·`Some(0)`(명시 OFF)·`Some(1..=9)`(무효)은 모두 꺼짐으로 본다.
pub(super) fn moachigi_is_enabled(chord_window_ms: Option<u16>) -> bool {
    matches!(chord_window_ms, Some(n) if (10..=200).contains(&n))
}

/// 현재 자판 프로필의 moachigi capability + config `chord_window` 상태를 UI 에 반영.
/// - supported: 프로필이 `moachigi` capability 를 선언한 자판인가(안마태 등).
/// - enabled: `chord_window_ms` 가 유효 활성값인가.
/// - window: 슬라이더 표시값(비활성이면 권장 기본 60ms).
pub(super) fn push_moachigi_to_ui(ui: &SettingsWindow, cfg: &Config, profile: Option<&LayoutProfile>) {
    let supported = profile.is_some_and(|p| p.moachigi.is_some());
    let cw = cfg.engine.korean.chord_window_ms;
    let enabled = moachigi_is_enabled(cw);
    ui.set_moachigi_supported(supported);
    ui.set_moachigi_enabled(enabled);
    ui.set_moachigi_window(if enabled { f32::from(cw.unwrap()) } else { 60.0 });
    // bidirectional_combine 은 chord 활성과 독립 — GTK 표시 규칙(OPT-IN, None→OFF)과 동일.
    ui.set_moachigi_bidirectional(cfg.engine.korean.bidirectional_combine.unwrap_or(false));
    // 끌어오기(vowel pull) — 자판이 supports_vowel_pull 일 때만 스위치 노출.
    // 규칙 세트를 끄면 대상이 사라지므로 엔진과 같은 방식으로 최종 조합에서 판정한다.
    ui.set_vowel_pull_supported(
        profile.is_some_and(unim::keystroke::profile::LayoutProfile::vowel_pull_enabled)
            && unim::input_engine::vowel_pull_active_for(cfg),
    );
    ui.set_vowel_pull_stretch_cancel(cfg.engine.korean.vowel_pull.stretch_cancel);
    // 홀로 쌍자음 풀어쓰기 — 끌어오기와 무관하게 활성 조합에 X+X=쌍초성 규칙이 있을 때 노출.
    ui.set_unpack_lone_supported(unim::input_engine::unpack_lone_double_available_for(cfg));
    ui.set_unpack_lone_index(
        i32::try_from(UnpackLoneDouble::all()
            .iter()
            .position(|m| *m == cfg.engine.korean.unpack_lone_double)
            .unwrap_or(0)).unwrap_or(i32::MAX),
    );
}

/// 선택된 한글 자판이 '세벌식 순아래'인지 — 접근성 추천 배지 노출 판정.
pub(super) fn is_noshift_layout(cfg: &Config) -> bool {
    cfg.engine.korean.effective_layout_name() == KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT
}

thread_local! {
    /// (자판 이름, 모아치기 지원 여부) 캐시 — 프리셋 판정이 저장 때마다 프로필 레지스트리를
    /// 다시 읽지 않게 한다. 자판 이름이 바뀌면 다시 계산한다.
    static MOACHIGI_SUPPORT_CACHE: RefCell<Option<(String, bool)>> = const { RefCell::new(None) };
}

/// 현재 한글 자판이 모아치기를 지원하는가(자판 이름 기준 캐시).
pub(super) fn layout_supports_moachigi(cfg: &Config) -> bool {
    let name = cfg.engine.korean.effective_layout_name();
    MOACHIGI_SUPPORT_CACHE.with(|c| {
        if let Some((n, v)) = c.borrow().as_ref()
            && *n == name {
                return *v;
            }
        let v = load_profile(&name).is_some_and(|p| p.moachigi.is_some());
        *c.borrow_mut() = Some((name, v));
        v
    })
}

/// 자판 파일이 바뀌어 위 캐시를 믿을 수 없을 때 비운다.
pub(super) fn forget_moachigi_support() {
    MOACHIGI_SUPPORT_CACHE.with(|c| c.borrow_mut().take());
}
