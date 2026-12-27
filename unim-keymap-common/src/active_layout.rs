//! UNIM 데몬의 현재 `korean.layout` 을 읽어 `LayoutProfile` 로 해석.
//!
//! 우선순위:
//! 1. 데몬 `DBus` `GetConfig("korean_layout")` 메서드 (blocking, 일반 `Proxy::call`).
//! 2. 폴백: `~/.config/unim/config.json` 의 `korean.layout` 직접 파싱
//!    (`unim::config::Config::load_from_default_path`).
//! 3. 최종 폴백: `ko_2bulstd` (두벌식 표준).
//!
//! 그 다음 `ProfileRegistry::find_raw` 로 `LayoutProfile` 인스턴스를 얻는다 —
//! 사용자 정의 layout 도 그대로 지원.

use unim::config::Config;
use unim::keystroke::profile::{LayoutProfile, ProfileRegistry};

const FALLBACK_LAYOUT: &str = "ko_2bulstd";
const FALLBACK_EN_LAYOUT: &str = "en_qwerty";

/// 데몬 `DBus` 로 임의 config 키 값을 읽는다 (blocking). 실패하면 None.
/// Windows 는 데몬이 없어 늘 None — config 파일(`%APPDATA%\unim\config.json`)을 읽는다.
#[cfg(not(target_os = "linux"))]
fn read_config_via_dbus(_key: &str) -> Option<String> {
    None
}

#[cfg(target_os = "linux")]
fn read_config_via_dbus(key: &str) -> Option<String> {
    use unim_dbus::{BUS_NAME, INPUT_METHOD_PATH};
    let conn = zbus::blocking::Connection::session().ok()?;
    let proxy = zbus::blocking::Proxy::new(
        &conn,
        BUS_NAME,
        INPUT_METHOD_PATH,
        "org.atit.unim.InputMethod",
    )
    .ok()?;
    let val: String = proxy.call("GetConfig", &(key,)).ok()?;
    let trimmed = val.trim().trim_matches('"').to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn read_korean_layout_via_dbus() -> Option<String> {
    read_config_via_dbus("korean_layout")
}

fn read_english_layout_via_dbus() -> Option<String> {
    read_config_via_dbus("english_layout")
}

/// 현재 활성 영문 자판 코드 (예: "`en_qwerty`"). `DBus` → config → fallback 순.
#[must_use]
pub fn read_english_layout_name() -> String {
    if let Some(name) = read_english_layout_via_dbus() {
        return name;
    }
    let cfg = Config::load_from_default_path();
    let name = cfg.engine.english.layout.trim().to_string();
    if !name.is_empty() {
        return name;
    }
    FALLBACK_EN_LAYOUT.to_string()
}

/// 활성 영문 자판 코드 + `LayoutProfile`. 빌트인에 없으면 (name, None) — 호출자가 폴백.
#[must_use]
pub fn load_active_english_profile() -> (String, Option<LayoutProfile>) {
    let mut registry = ProfileRegistry::new();
    let _ = registry.scan();
    let name = read_english_layout_name();
    let resolve = |n: &str| {
        let raw = registry.find_raw(n)?;
        unim::keystroke::profile::resolve_inherits(&raw, &registry).ok()
    };
    let profile = resolve(&name).or_else(|| resolve("en_qwerty"));
    (name, profile)
}

/// 영문 자판 코드를 사용자에게 보일 짧은 라벨로 변환 (`en_qwerty` → "QWERTY").
#[must_use]
pub fn english_layout_label(code: &str) -> String {
    match code {
        "en_qwerty" => "QWERTY".to_string(),
        "en_dvorak" => "Dvorak".to_string(),
        "en_workman" => "Workman".to_string(),
        "en_colemak" => "Colemak".to_string(),
        other => other.to_string(),
    }
}

/// 데몬이 알려 준 한글 자판 이름(정규화 전 raw).
fn requested_korean_layout_name() -> String {
    if let Some(name) = read_korean_layout_via_dbus() {
        return name;
    }
    let cfg = Config::load_from_default_path();
    let name = cfg.engine.korean.layout.trim().to_string();
    if !name.is_empty() {
        return name;
    }
    FALLBACK_LAYOUT.to_string()
}

/// 이름으로 프로필을 찾고 `inherits` 를 공유 해석기로 풀어 낸다 (정규화한 이름도 시도).
fn resolve_profile(registry: &ProfileRegistry, name: &str) -> Option<(String, LayoutProfile)> {
    let normalized = unim::config::normalize_korean_layout_name(name);
    for cand in [name.to_string(), normalized] {
        if let Some(raw) = registry.find_raw(&cand)
            && let Ok(p) = unim::keystroke::profile::resolve_inherits(&raw, registry)
        {
            return Some((cand, p));
        }
    }
    None
}

thread_local! {
    /// (요청한 이름, 실제 쓰는 이름) — 없는 자판에 대해 안내를 한 번만 내고 폴링을 싸게 하려는 캐시.
    static LAST_RESOLVED: std::cell::RefCell<Option<(String, String, bool)>> =
        const { std::cell::RefCell::new(None) };
}

thread_local! {
    /// 못 찾은 자판 이름 — UI 가 안내(토스트)를 한 번 띄우도록 `take_fallback_notice` 가 꺼내 간다.
    static PENDING_FALLBACK: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

/// 설정된 자판을 못 찾아 내장으로 폴백했다면 그 요청 이름을 한 번만 돌려준다 (같은 조건에서는 다시 내지 않는다).
#[must_use]
pub fn take_fallback_notice() -> Option<String> {
    PENDING_FALLBACK.with(|c| c.borrow_mut().take())
}

/// 현재 실제로 쓰는 한글 자판 이름. 데몬이 알려 준 자판을 못 찾으면 내장 `ko_2bulstd` 로 폴백한 이름을
/// 돌려준다 — 그래야 폴링이 "요청 이름 != 화면 이름" 으로 2초마다 다시 읽지 않는다.
/// 못 찾은 자판은 처음 한 번만 stderr 에 알린다.
#[must_use]
pub fn read_korean_layout_name() -> String {
    let requested = requested_korean_layout_name();
    if let Some(name) = LAST_RESOLVED.with(|c| match &*c.borrow() {
        Some((req, eff, true)) if *req == requested => Some(eff.clone()),
        _ => None,
    }) {
        return name;
    }
    let registry = ProfileRegistry::new();
    let (effective, found) = if let Some((name, _)) = resolve_profile(&registry, &requested) {
        (name, true)
    } else {
        // 같은 요청에 대해서는 한 번만 알린다 (자판 파일이 나중에 생기면 다음 폴링에 잡힌다).
        let already = LAST_RESOLVED
            .with(|c| matches!(&*c.borrow(), Some((req, _, false)) if *req == requested));
        if !already {
            eprintln!(
                "[unim] 자판 '{requested}' 을(를) 찾거나 해석하지 못해 내장 {FALLBACK_LAYOUT} 으로 표시합니다."
            );
            PENDING_FALLBACK.with(|c| *c.borrow_mut() = Some(requested.clone()));
        }
        (FALLBACK_LAYOUT.to_string(), false)
    };
    LAST_RESOLVED.with(|c| *c.borrow_mut() = Some((requested, effective.clone(), found)));
    effective
}

/// 데몬의 활성 자판을 `LayoutProfile` 로 해석 (`inherits` 해석 포함).
///
/// 반환: (`layout_name`, profile).
/// 어떤 이유로든 빌트인/사용자 어디에서도 못 찾으면 `ko_2bulstd` 로 폴백.
///
/// # Panics
///
/// 내장 자판 `ko_2bulstd` 가 빌드에서 빠졌으면 멈춘다(일어나지 않는다).
#[must_use]
pub fn load_active_profile() -> (String, LayoutProfile) {
    let mut registry = ProfileRegistry::new();
    let _ = registry.scan();

    let name = read_korean_layout_name();
    if let Some(found) = resolve_profile(&registry, &name) {
        return found;
    }
    let p = registry
        .find_raw(FALLBACK_LAYOUT)
        .expect("ko_2bulstd builtin profile must exist");
    (FALLBACK_LAYOUT.to_string(), p)
}
