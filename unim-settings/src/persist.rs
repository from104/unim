//! 설정 저장과 다른 프로그램이 바꾼 값 병합

use std::cell::RefCell;
use super::{SettingsWindow, Tr};
use slint::{ComponentHandle, SharedString};
use unim::config::{Config, EngineConfig};
use super::platform;
use super::key_check::{collect_invalid_keys, fully_invalid_required_field, invalid_keys_status};
use super::presets::push_preset_state;

/// [`persist_and_report`] 의 결과.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SaveOutcome {
    Saved,
    /// 필수 단축키 칸이 전부 무효라 쓰지 않았다. 사용자가 그 칸을 고치면 다음 저장에 함께 들어가도록
    /// 화면 값을 그대로 둔다.
    Rejected,
    /// 파일에 쓰지 못했다. 화면이 적용된 것처럼 보이지 않게 호출부가 되돌린다.
    Failed,
}

/// 저장에 실패해 `saved` 로 되돌릴 때, 글 칸에 치던 값(`tried`)은 남긴다. 글 칸은 화면도 되돌리지
/// 않으므로(치던 글이 사라지지 않게) 설정도 화면과 같게 두어 다음 저장에 함께 들어가게 한다.
pub(super) fn keep_typed_text(saved: &mut EngineConfig, tried: &EngineConfig) {
    saved.toggle_keys.clone_from(&tried.toggle_keys);
    saved.hanja_keys.clone_from(&tried.hanja_keys);
    saved.korean.word_mode_apps.clone_from(&tried.korean.word_mode_apps);
    saved.auto_english.trigger_keys.clone_from(&tried.auto_english.trigger_keys);
    saved.screen_keyboard_keys.clone_from(&tried.screen_keyboard_keys);
    saved.keypad_keys.clone_from(&tried.keypad_keys);
    saved.voice.toggle_keys.clone_from(&tried.voice.toggle_keys);
    let (s, t) = (&mut saved.auto_typefix, &tried.auto_typefix);
    s.toggle_enabled_keys.clone_from(&t.toggle_enabled_keys);
    s.toggle_forward_keys.clone_from(&t.toggle_forward_keys);
    s.toggle_reverse_keys.clone_from(&t.toggle_reverse_keys);
}

/// config 저장 + 저장 후 상태줄 문구 결정을 한 곳으로 수렴하는 헬퍼.
///
/// 상태줄은 "이 저장의 결과" 를 말하는 1줄 슬롯이다. 무효 표기가 남아 있으면 그 키는
/// 엔진에서 조용히 죽으므로, **어떤 config 저장 경로(`persist_config` 경유)든** 그
/// 사실이 자기 문구(적용됨/강도 적용/모아치기 켬 …)보다 우선한다 — 경로마다 자기
/// 문구로 덮으면 경고가 점멸한다(B1). blacklist/userdict 처럼 자체 파일로 저장하는
/// 비-config 경로는 이 헬퍼를 타지 않아 자기 문구가 그대로 나온다(현행 유지).
///
/// * 필수 필드 전 항목 무효  → `keys_all_invalid` 반려 — 저장하지 않는다(최우선)
/// * 저장 성공 + 무효 키 있음 → `invalid_keys_status` 경고
/// * 저장 성공 + 전부 유효   → 호출부의 `own`
/// * 저장 실패               → `save_failed` (경고보다 우선 — 저장 자체가 안 됐다)
///
/// 병기(자기 문구 + 경고)는 채택하지 않는다: 상태줄이 1줄이라 4군 문구가 잘리고,
/// 새 Slint 조합 문자열(+ .po 항목)이 필요해진다. 자기 문구가 정보성인 경로
/// (강도 적용·모아치기 창 ms·기본값 복원)는 슬라이더/스위치/토스트가 이미 시각
/// 피드백을 주므로 문구를 양보해도 정보 손실이 없다.
///
/// 호출부는 되돌리기 토스트처럼 '저장됐다'를 전제한 표시를 반환값으로 가르고,
/// [`SaveOutcome::Failed`] 면 설정과 화면을 바꾸기 전으로 되돌린다. 프리셋 '적용됨' 표시도
/// 저장된 뒤에만 갱신한다.
#[must_use]
pub(super) fn persist_and_report(
    ui: &SettingsWindow,
    cfg: &Config,
    label: &str,
    own: SharedString,
) -> SaveOutcome {
    let tr = ui.global::<Tr>();
    // 전 항목 무효인 필수 키 필드가 있으면 저장 자체를 반려 — config 는 통째로
    // 저장되므로 무관한 항목의 저장이라도 그 파일 쓰기가 죽은 키 목록을 함께
    // 영속화한다. UI 값은 남겨 두어 사용자가 바로 고칠 수 있게 한다.
    if let Some(idx) = fully_invalid_required_field(cfg) {
        let field = match idx {
            0 => tr.get_key_field_toggle(),
            1 => tr.get_key_field_hanja(),
            _ => tr.get_key_field_auto_english(),
        };
        ui.set_status_text(tr.invoke_keys_all_invalid(field));
        return SaveOutcome::Rejected;
    }
    match persist_config(cfg, label) {
        Ok(()) => {
            let invalid = collect_invalid_keys(cfg);
            ui.set_status_text(invalid_keys_status(ui, &invalid).unwrap_or(own));
            push_preset_state(ui, cfg);
            SaveOutcome::Saved
        }
        Err(err) => {
            ui.set_status_text(tr.invoke_save_failed(err.to_string().into()));
            SaveOutcome::Failed
        }
    }
}

/// config.json 저장 + (Linux) 데몬 통지를 한 곳으로 수렴하는 헬퍼.
///
/// 기존 GTK 설정창의 `save_and_notify` 와 동일했던 계약:
///   ① `Config::save_to_default_path()` 로 파일 선저장
///   ② 성공 시에만 `platform::notify_config_saved` 로 데몬에 통지
///      (Linux = `DBus` `SetConfigJson` fire-and-forget → 데몬이 저장 +
///       `ConfigChangedJson` 브로드캐스트, Windows = no-op — TSF DLL 이 mtime 폴링).
/// 저장 실패 시 통지하지 않고 `Err` 를 그대로 돌려 호출부가 상태 문구를 정하게 한다.
/// 모든 config 저장 사이트를 이 헬퍼로 수렴해 통지 누락을 구조적으로 막는다
/// (blacklist/userdict 저장은 데몬 mtime 감지로 충분하므로 이 헬퍼를 쓰지 않는다).
pub(crate) fn persist_config(cfg: &Config, label: &str) -> Result<(), unim::config::ConfigError> {
    // F7: 저장 직전 디스크 상태를 재로드해 UI 가 소유하지 않은 필드(데몬/CLI 가
    // 설정 창이 뜬 사이 라이브로 바꿨을 수 있는 값)를 보존한다. UI-소유 필드만
    // in-memory 값으로 덮어써 저장하고, 실제 저장된 config 로 데몬에 통지한다.
    //
    // 창을 열 때 설정을 읽지 못했으면 화면 값은 사용자의 설정이 아니라 기본값이다. 파일이 그새
    // 풀렸어도 합치지 않고 거부한다(오류 문구가 다시 열도록 안내한다).
    if cfg.load_failed {
        return cfg.save_to_default_path();
    }
    let mut disk = Config::load_from_default_path();
    merge_ui_owned(&mut disk, cfg);
    disk.save_to_default_path()?;
    // 검증자 지적(BLOCKER, M-07 재발): baseline 을 "세션 시작값" 으로 고정해 두면
    // 세션 중 어떤 필드를 껐다가 다시 켜서(=세션 시작값으로 복귀) 저장하면
    // `merge_field` 가 "미변경" 으로 오판해 disk(이전 저장값)를 그대로 보존해버려
    // 방금 한 저장이 무시된다. baseline 을 "마지막으로 저장한 값" 으로 갱신해
    // `unim-tsf/src/settings_dialog.rs` 의 저장 후 baseline 갱신 계약과 맞춘다.
    //
    // 기준은 디스크 값(`disk`)이 아니라 **화면 값**(`cfg`)이다. `disk` 로 두면 이번에 보존한 외부
    // 변경이 화면 값과 달라 보여, 다음 저장이 그것을 "사용자가 바꾼 값" 으로 오판해 되돌린다.
    set_config_baseline(cfg);
    platform::notify_config_saved(&disk, label);
    Ok(())
}

thread_local! {
    /// M-07(GAP-config-02) 세션 baseline — 설정 창 시작 시 로드된 config 의 스냅샷(세션
    /// 동안 불변, `set_config_baseline` 로 1회 고정). `merge_ui_owned` 가 "이 세션에서
    /// 사용자가 실제로 이 필드를 건드렸는가" 를 판별하는 데만 쓴다. Slint 이벤트 루프는
    /// 메인 스레드 단일 실행이라 스레드 간 공유가 필요 없어 `Mutex` 대신 `thread_local`.
    pub(super) static CONFIG_BASELINE: RefCell<Option<Config>> = const { RefCell::new(None) };
}

/// `main()` 시작 시 1회 호출 — 이후 세션 동안 `merge_ui_owned` 의 lost-update 판별
/// 기준선을 고정한다. 테스트 등 호출하지 않는 경로는 baseline 이 `None` 으로 남아
/// 종전과 동일하게 "UI 값 무조건 우선" 으로 동작한다(회귀 0).
pub(super) fn set_config_baseline(cfg: &Config) {
    CONFIG_BASELINE.with(|b| *b.borrow_mut() = Some(cfg.clone()));
}

/// `Debug` 포맷 비교로 값 동치를 판정한다. `merge_field` 가 다루는 타입 다수
/// (`AutoTypeFixConfig` 등)가 `PartialEq` 를 구현하지 않아(코어 `src/config.rs` 소유,
/// 이 크레이트에서 손댈 수 없음) 이미 파생돼 있는 `Debug` 로 근사 동치를 본다 —
/// "세션 중 안 바뀜" 판정에만 쓰이므로 정확한 구조적 동치가 아니어도 충분하다.
fn debug_eq<T: std::fmt::Debug>(a: &T, b: &T) -> bool {
    format!("{a:?}") == format!("{b:?}")
}

/// M-07(GAP-config-02): baseline 대비 세션 중 미변경이면 disk(외부 변경, 예: CLI) 값을
/// 보존하고, 변경됐으면 ui(이 세션에서 사용자가 실제로 바꾼 값)를 확정한다. baseline
/// 미확보(`None`)면 종전과 동일하게 무조건 ui 를 채택한다.
fn merge_field<T: Clone + std::fmt::Debug>(dst: &mut T, baseline: Option<&T>, ui: &T) {
    match baseline {
        Some(b) if debug_eq(b, ui) => {} // 세션 중 미변경 — disk(외부 변경) 보존.
        _ => *dst = ui.clone(),
    }
}

/// F7: 디스크에서 재로드한 `disk` 에 UI 가 소유·편집하는 필드만 in-memory(`ui`)
/// 값으로 덮어쓴다. UI 가 노출하지 않는 필드는 `disk` 값을 그대로 보존해, 설정
/// 창이 열려 있는 동안 외부(데몬/CLI)에서 바뀐 값을 저장 시 되돌리지 않게 한다.
///
/// UI-소유 필드(이 설정앱이 실제 편집하는 것):
///   `engine.{default_category`, `mode_sharing`, `toggle_keys`, `hanja_keys`, `screen_keyboard_keys`, `keypad_enabled`, `keypad_keys`, `app_rules`,
///           `toggle_announce_beep`, `auto_typefix`, `auto_english`, notify,
///           snippet.{enabled, trigger, `exclude_apps`, `register_keys`, `undo_keys`}},
///   engine.korean.{layout, `active_rule_sets`, `layout_rule_sets`, `bidirectional_combine`,
///                  `chord_window_ms`, `vowel_pull.stretch_cancel`, `unpack_lone_double`, `keypad_layout`, `keypad_popup`, `keypad_popup_opacity`, `keypad_arrangement`, `keypad_repeat_timeout_ms`, `commit_unit`, `hanja_output_format`, `word_mode_apps`},
///   engine.english.{layout, keypad}.
/// `ignore_key_repeat` 는 양 플랫폼 UI-소유(Windows·Linux 모두 설정에 노출)라 UI 값으로
///   덮어쓴다 — Linux 는 데몬 repeat 게이트가 이 값을 집행한다.
///
/// M-07(GAP-config-02): 위 목록은 "UI-소유 필드는 disk 값을 무조건 덮어쓴다" 는 뜻이라,
/// 설정 창이 떠 있는 동안 CLI/DBus 가 UI-소유 필드를 바꿔도 저장 시 그 변경이 사라졌다
/// (창 시작 시점 in-memory 값이 항상 이김). 이제 각 필드는 세션 baseline 대비 "이 세션
/// 에서 사용자가 실제로 건드렸는가" 로 한 번 더 걸러, 안 건드린 필드는 disk(외부 변경)
/// 값을 보존한다. baseline 부재(테스트 등)는 종전 동작(ui 우선)과 바이트 동일하다.
#[allow(clippy::too_many_lines)] // 설정 칸마다 한 줄
pub(super) fn merge_ui_owned(disk: &mut Config, ui: &Config) {
    let baseline = CONFIG_BASELINE.with(|b| b.borrow().clone());
    let be = baseline.as_ref().map(|c| &c.engine);
    let bk = be.map(|e| &e.korean);

    let d = &mut disk.engine;
    let u = &ui.engine;

    merge_field(&mut d.default_category, be.map(|e| &e.default_category), &u.default_category);
    merge_field(&mut d.mode_sharing, be.map(|e| &e.mode_sharing), &u.mode_sharing);
    merge_field(&mut d.screen_keyboard_keys, be.map(|e| &e.screen_keyboard_keys), &u.screen_keyboard_keys);
    merge_field(&mut d.keypad_enabled, be.map(|e| &e.keypad_enabled), &u.keypad_enabled);
    merge_field(&mut d.keypad_keys, be.map(|e| &e.keypad_keys), &u.keypad_keys);
    merge_field(&mut d.toggle_keys, be.map(|e| &e.toggle_keys), &u.toggle_keys);
    merge_field(&mut d.hanja_keys, be.map(|e| &e.hanja_keys), &u.hanja_keys);
    merge_field(&mut d.app_rules, be.map(|e| &e.app_rules), &u.app_rules);
    merge_field(
        &mut d.toggle_announce_beep,
        be.map(|e| &e.toggle_announce_beep),
        &u.toggle_announce_beep,
    );
    merge_field(&mut d.auto_typefix, be.map(|e| &e.auto_typefix), &u.auto_typefix);
    merge_field(&mut d.auto_english, be.map(|e| &e.auto_english), &u.auto_english);
    merge_field(&mut d.notify, be.map(|e| &e.notify), &u.notify);
    // 상용구 설정: 필드별로 합친다(창이 열린 동안 CLI 가 바꾼 다른 필드를 되돌리지 않는다).
    merge_field(&mut d.snippet.enabled, be.map(|e| &e.snippet.enabled), &u.snippet.enabled);
    merge_field(&mut d.snippet.trigger, be.map(|e| &e.snippet.trigger), &u.snippet.trigger);
    merge_field(
        &mut d.snippet.exclude_apps,
        be.map(|e| &e.snippet.exclude_apps),
        &u.snippet.exclude_apps,
    );
    merge_field(
        &mut d.snippet.register_keys,
        be.map(|e| &e.snippet.register_keys),
        &u.snippet.register_keys,
    );
    merge_field(
        &mut d.snippet.undo_keys,
        be.map(|e| &e.snippet.undo_keys),
        &u.snippet.undo_keys,
    );
    merge_field(&mut d.korean.layout, bk.map(|k| &k.layout), &u.korean.layout);
    merge_field(
        &mut d.korean.active_rule_sets,
        bk.map(|k| &k.active_rule_sets),
        &u.korean.active_rule_sets,
    );
    merge_field(
        &mut d.korean.layout_rule_sets,
        bk.map(|k| &k.layout_rule_sets),
        &u.korean.layout_rule_sets,
    );
    merge_field(
        &mut d.korean.bidirectional_combine,
        bk.map(|k| &k.bidirectional_combine),
        &u.korean.bidirectional_combine,
    );
    merge_field(
        &mut d.korean.vowel_pull.stretch_cancel,
        bk.map(|k| &k.vowel_pull.stretch_cancel),
        &u.korean.vowel_pull.stretch_cancel,
    );
    merge_field(
        &mut d.korean.unpack_lone_double,
        bk.map(|k| &k.unpack_lone_double),
        &u.korean.unpack_lone_double,
    );
    merge_field(
        &mut d.korean.keypad_layout,
        bk.map(|k| &k.keypad_layout),
        &u.korean.keypad_layout,
    );
    // 창을 열어 둔 사이 단축키로 껐어도, 여기서 자판을 새로 고르거나 영문을 켰으면 켠다.
    let picked = bk.is_some_and(|k| k.keypad_layout != u.korean.keypad_layout) && !u.korean.keypad_layout.is_empty();
    let latin = be.is_some_and(|e| !e.english.keypad) && u.english.keypad;
    if picked || latin {
        d.keypad_enabled = true;
    }
    merge_field(
        &mut d.korean.keypad_arrangement,
        bk.map(|k| &k.keypad_arrangement),
        &u.korean.keypad_arrangement,
    );
    merge_field(
        &mut d.korean.keypad_repeat_timeout_ms,
        bk.map(|k| &k.keypad_repeat_timeout_ms),
        &u.korean.keypad_repeat_timeout_ms,
    );
    merge_field(&mut d.korean.keypad_popup, bk.map(|k| &k.keypad_popup), &u.korean.keypad_popup);
    merge_field(
        &mut d.korean.keypad_popup_opacity,
        bk.map(|k| &k.keypad_popup_opacity),
        &u.korean.keypad_popup_opacity,
    );
    merge_field(
        &mut d.korean.chord_window_ms,
        bk.map(|k| &k.chord_window_ms),
        &u.korean.chord_window_ms,
    );
    merge_field(&mut d.korean.commit_unit, bk.map(|k| &k.commit_unit), &u.korean.commit_unit);
    merge_field(
        &mut d.korean.hanja_output_format,
        bk.map(|k| &k.hanja_output_format),
        &u.korean.hanja_output_format,
    );
    merge_field(
        &mut d.korean.word_mode_apps,
        bk.map(|k| &k.word_mode_apps),
        &u.korean.word_mode_apps,
    );
    merge_field(&mut d.english.keypad, be.map(|e| &e.english.keypad), &u.english.keypad);
    merge_field(&mut d.english.layout, be.map(|e| &e.english.layout), &u.english.layout);
    // ignore_key_repeat: 양 플랫폼 UI-소유 (Linux 데몬 집행 + UI 노출과 정합).
    merge_field(&mut d.ignore_key_repeat, be.map(|e| &e.ignore_key_repeat), &u.ignore_key_repeat);
    // 음성 입력 토글 단축키: Linux UI 소유(GTK 설정창과 같은 필드).
    // 모델별 옵션은 CLI(`unim-cli voice model option`)도 직접 쓰므로 키 단위로 합친다 — 이 창에서 바꾼 모델의
    // 항목만 덮고, 창이 열린 동안 밖에서 바꾼 다른 모델의 항목은 남긴다.
    let disk_opts = d.voice.model_options.clone();
    // 필드마다 합친다 — 키워드 하나를 더해도 창이 열린 동안 CLI 가 바꾼 모델·장치를 되돌리지 않게.
    let bv = be.map(|e| &e.voice);
    merge_field(&mut d.voice.toggle_keys, bv.map(|v| &v.toggle_keys), &u.voice.toggle_keys);
    merge_field(&mut d.voice.backend, bv.map(|v| &v.backend), &u.voice.backend);
    merge_field(&mut d.voice.engine, bv.map(|v| &v.engine), &u.voice.engine);
    merge_field(&mut d.voice.model, bv.map(|v| &v.model), &u.voice.model);
    merge_field(&mut d.voice.bar_visible, bv.map(|v| &v.bar_visible), &u.voice.bar_visible);
    merge_field(&mut d.voice.beep, bv.map(|v| &v.beep), &u.voice.beep);
    merge_field(&mut d.voice.microphone, bv.map(|v| &v.microphone), &u.voice.microphone);
    merge_field(&mut d.voice.key_interrupt, bv.map(|v| &v.key_interrupt), &u.voice.key_interrupt);
    let base_opts = be.map(|e| &e.voice.model_options);
    let mut merged = disk_opts;
    let keys: std::collections::BTreeSet<&String> =
        u.voice.model_options.keys().chain(base_opts.into_iter().flat_map(|b| b.keys())).collect();
    for k in keys {
        let ui_v = u.voice.model_options.get(k);
        if base_opts.is_some_and(|b| b.get(k) == ui_v) {
            continue; // 이 창에서 안 바꿈 — 디스크 값 유지
        }
        // 옵션 하나씩 — 이 창에서 문장부호만 바꿨으면 CLI 가 바꾼 키워드 쓰기는 남긴다.
        let (base, new) = (base_opts.and_then(|b| b.get(k)).cloned(), ui_v.cloned().unwrap_or_default());
        let base = base_opts.map(|_| base.unwrap_or_default());
        let o = merged.entry(k.clone()).or_default();
        merge_field(&mut o.itn, base.as_ref().map(|b| &b.itn), &new.itn);
        merge_field(&mut o.punctuation, base.as_ref().map(|b| &b.punctuation), &new.punctuation);
        merge_field(&mut o.language, base.as_ref().map(|b| &b.language), &new.language);
        merge_field(&mut o.keywords, base.as_ref().map(|b| &b.keywords), &new.keywords);
        if o.is_default() {
            merged.remove(k);
        }
    }
    d.voice.model_options = merged;
    // 키워드도 CLI(`unim-cli voice keyword`)가 쓴다 — 이 창에서 넣고 뺀 낱말만 옮긴다.
    let base_kw = be.map(|e| e.voice.keywords.as_slice()).unwrap_or_default();
    let mut kw = std::mem::take(&mut d.voice.keywords);
    let has = unim::voice_models::keywords::contains;
    kw.retain(|k| !has(base_kw, k) || has(&u.voice.keywords, k));
    for k in u.voice.keywords.iter().filter(|k| !has(base_kw, k)) {
        if !has(&kw, k) {
            kw.push(k.clone());
        }
    }
    d.voice.keywords = kw;
}
