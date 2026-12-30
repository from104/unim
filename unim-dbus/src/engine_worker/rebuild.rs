//! 설정 변경에 따른 한글 문맥 재구성과 팝업 렌더 상태

use std::collections::HashMap;
use crate::service::{
    popup_render_flags, PopupRenderPayload,
};
use unim::config::Config;
use unim::input_engine::InputEngine;
use super::word_gate::{WordGateVerdict, apply_word_gate, context_word_gate_verdict, log_word_gate};

/// 한국어 컨텍스트 재구성이 **실제로 필요한지** 판정하기 위한 지문.
///
/// `rebuild_korean_context()` + `build_korean_context()` 가 읽는 config 필드만 모은다
/// (`src/input_engine/engine.rs::rebuild_korean_context`,
///  `src/input_engine/mod.rs::build_korean_context`, `compute_chord_window_ms`).
/// 값이 그대로면 재구성은 순수한 낭비인 데다 `flush_preedit()` 로 조합을 끊으므로,
/// 이 지문이 바뀔 때만 재구성한다.
///
/// `KoreanConfig` 에 `PartialEq` 를 새로 달지 않고 `Debug` 문자열로 비교하는 이유:
/// 이 함수는 리로드가 실제로 일어난 순간에만 도는 저빈도 경로이고, config 타입에
/// derive 를 추가하면 3지점 싱크(엔진/GUI/CLI) 밖의 타입까지 파급되기 때문이다.
///
/// ⚠️ `korean.layout_rule_sets`(GUI 전용 캐시)와 ATF·전환키 설정은 일부러 뺐다 —
/// 전자는 데몬이 읽지 않고, 후자는 비파괴 재적용(`set_atf_hotkeys`/`set_switch_keys`)
/// 이라 조합을 끊지 않는다.
///
/// ⚠️ config.json **밖의** 입력도 한 항목 들어간다 — 사용자 자판 프로필 디렉토리
/// (`~/.config/unim/layouts/`). `build_korean_context`(`src/input_engine/mod.rs`)와
/// `compute_chord_window_ms`(`src/input_engine/engine.rs`)는 재구성 때마다
/// `ProfileRegistry::new()` 로 이 디렉토리를 새로 스캔한다. 종전에는 config.json 의
/// 아무 값이나 바뀌면 재구성이 돌아 프로필 편집이 딸려 반영됐는데, 지문 게이트를
/// 달면 한국어 필드가 바뀌어야만 돈다. 그래서 디렉토리·파일 mtime 지문
/// (`user_dir_fingerprint`)을 넣어 그 경로를 되살린다.
pub(super) fn korean_context_fingerprint(config: &Config) -> String {
    let k = &config.engine.korean;
    format!(
        "{}|{:?}|{:?}|{:?}|{:?}|{:?}|{}|{:?}|{}|{:?}|{}|{}|{}|{:?}",
        k.effective_layout_name(),
        k.active_rule_sets,
        k.bidirectional_combine,
        k.chord_window_ms,
        k.commit_unit,
        k.word_mode_apps,
        // 끌어오기 늘여쓰기 되돌리기 — 엔진 컨텍스트 생성 시 주입되므로 지문에 포함.
        k.vowel_pull.stretch_cancel,
        // 홀로 쌍자음 풀어쓰기(layout/on/off) — 컨텍스트 생성 시 주입된다.
        k.unpack_lone_double,
        // 키패드 자판·배치·자동 확정 — 컨텍스트와 엔진 캐시에 주입된다.
        config.engine.keypad_layout(),
        k.keypad_arrangement.as_str(),
        k.keypad_repeat_timeout_ms,
        config.engine.english_keypad(),
        // 영어 자판은 한국어 키맵 생성(`create_keyboard_map`)의 짝이므로 함께 본다.
        config.engine.english.layout,
        // 사용자 자판 프로필 디렉토리의 변화(파일 추가·삭제·제자리 편집).
        unim::keystroke::profile::user_dir_fingerprint(),
    )
}

/// 리로드된 설정을 한 컨텍스트에 **파괴적으로** 재적용한다.
///
/// `rebuild_korean_context()` 는 조합 중이던 글자를 `flush_preedit()` 로 밀어내므로
/// 호출부는 `engine.is_composing()` 이 false 임을 보장해야 한다(그래서 이름에 파괴적
/// 이라 적는다). 조합 중이면 호출을 미루는 것이 호출부의 책임이다.
pub(super) fn apply_korean_rebuild(
    engine: &mut InputEngine,
    config: &Config,
    context_id: u32,
    context_windows: &HashMap<u32, String>,
    phase: &str,
) {
    engine.rebuild_korean_context(config);
    engine.set_english_layout(config.engine.english.layout.clone());

    // word 모드 게이트 재적용: rebuild_korean_context 가 Word 면 전 컨텍스트
    // accumulate 를 켜므로, 컨텍스트별 게이트(터미널/XIM/Smart 앱판정·모아치기
    // 강등)로 재판정한다.
    let verdict = context_word_gate_verdict(config, context_windows, context_id);
    let desired = matches!(verdict, Some(WordGateVerdict::Allowed));
    // 게이트가 실제로 뒤집힐 때만 로깅 — 리로드는 열려 있는 모든 컨텍스트를 순회하므로
    // 무조건 로깅하면 다중 컨텍스트 스팸이 된다. word 모드 flip(=사용자가 체감하는
    // 변화) 시점만 남긴다.
    if engine.is_word_mode() != desired {
        log_word_gate(
            phase,
            context_id,
            context_windows,
            config.engine.korean.commit_unit,
            verdict,
        );
    }
    apply_word_gate(engine, desired);
}

/// 활성 popup 의 `view_model` 을 `DBus` payload 로 변환. popup 비활성이면 None.
///
/// engine 의 `home_row_labels` 를 `view_model` 에 주입 (이모지 카테고리 단축키 표시용).
pub(super) fn build_render_state(engine: &unim::input_engine::InputEngine) -> Option<PopupRenderPayload> {
    let state = engine.popup_state()?;
    let vm = state.view_model(engine.home_row_labels());

    let kind = match vm.kind {
        unim::popup::PopupKind::Hanja => 0u32,
        unim::popup::PopupKind::SpecialChar => 1u32,
        unim::popup::PopupKind::Emoji => 2u32,
    };

    let rows = u32::try_from(vm.cells.len()).unwrap_or(u32::MAX);
    let cols = u32::try_from(vm.cells.first().map_or(0, std::vec::Vec::len)).unwrap_or(u32::MAX);

    // column-major 직렬화: cells[col*rows + row] = cells[row][col]
    let mut cells_flat: Vec<(String, String, u32)> =
        Vec::with_capacity((rows * cols) as usize);
    for c in 0..cols as usize {
        for r in 0..rows as usize {
            let cell_opt = vm.cells.get(r).and_then(|row| row.get(c)).and_then(|x| x.as_ref());
            match cell_opt {
                Some(cd) => {
                    let mut flags = popup_render_flags::HAS_DATA;
                    if cd.is_selected {
                        flags |= popup_render_flags::SELECTED;
                    }
                    if cd.highlight.col {
                        flags |= popup_render_flags::COL_HIGHLIGHT;
                    }
                    if cd.highlight.row {
                        flags |= popup_render_flags::ROW_HIGHLIGHT;
                    }
                    if cd.is_bookmarked {
                        flags |= popup_render_flags::BOOKMARKED;
                    }
                    cells_flat.push((
                        cd.text.clone(),
                        cd.meaning.clone().unwrap_or_default(),
                        flags,
                    ));
                }
                None => {
                    cells_flat.push((String::new(), String::new(), 0));
                }
            }
        }
    }

    let col_headers: Vec<(String, bool)> = vm
        .col_headers
        .iter()
        .zip(vm.col_header_active.iter())
        .map(|(t, a)| (t.clone(), *a))
        .collect();
    let row_headers: Vec<(String, bool)> = vm
        .row_headers
        .iter()
        .zip(vm.row_header_active.iter())
        .map(|(t, a)| (t.clone(), *a))
        .collect();

    Some(PopupRenderPayload {
        kind,
        target: vm.target,
        header_text: vm.header_text,
        footer_text: vm.footer_text,
        show_footer: vm.show_footer,
        rows,
        cols,
        sel_row: u32::try_from(vm.sel_row).unwrap_or(u32::MAX),
        sel_col: u32::try_from(vm.sel_col).unwrap_or(u32::MAX),
        current_page: u32::try_from(vm.current_page).unwrap_or(u32::MAX),
        total_pages: u32::try_from(vm.total_pages).unwrap_or(u32::MAX),
        cells: cells_flat,
        col_headers,
        row_headers,
        expand_visible: vm.expand_visible,
        expand_text: vm.expand_text,
        tab_labels: vm.tab_labels,
        active_tab_index: u32::try_from(vm.active_tab_index).unwrap_or(u32::MAX),
    })
}

/// Popup RPC (`PopupChangePage` / `ToggleHanjaBookmark`) 라우팅 보정.
///
/// 호출 context (`caller`) 에 popup 이 활성이면 그대로 반환. 비활성이면
/// `popup_state` 가 `Some` 인 다른 context 를 찾아 그 ID 를 반환한다 — GNOME
/// extension 은 자체 `InputContext` 를 두지만, 실제 popup 은 다른 frontend
/// (`GTK4_IM`, Qt, XIM 등) 의 context 에 살 수 있다. 시그널은 글로벌 구독으로
/// 모두 받지만 RPC 만 호출 context 로 가는 비대칭을 보정한다.
///
/// 활성 popup 을 가진 context 가 없으면 `caller` 를 그대로 반환 — 호출자가
/// "no popup" no-op 분기로 빠지게 한다.
pub(super) fn resolve_popup_owner(contexts: &HashMap<u32, InputEngine>, caller: u32) -> u32 {
    if contexts
        .get(&caller)
        .and_then(|e| e.popup_state())
        .is_some()
    {
        return caller;
    }
    contexts
        .iter()
        .find(|(_, e)| e.popup_state().is_some())
        .map_or(caller, |(id, _)| *id)
}
