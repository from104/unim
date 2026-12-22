// tests_chord.rs
//! `chord_window_ms` (옵션 2) 통합 테스트.
//!
//! ## 테스트 전략
//!
//! chord 경로는 `InputEngine` 레벨에서 `chord_buffer.window_ms`를 직접 주입해 테스트한다.
//! - `window_ms=0`: 기존 즉시 처리 (회귀 0)
//! - `window_ms=5000`: 아주 긴 윈도우로 만료 없이 버퍼 동작 검증
//!
//! C-1 / C-2 시나리오는 `force_flush를` 통해 음절 경계를 명시적으로 제어한다.

#[cfg(test)]
mod tests {
    use crate::config::Config;
    use crate::hangul::composer::JamoMeta;
    use crate::hangul::jamo::{Cho, Jong, Jung, JamoEnum};
    use crate::input_engine::chord_compose::{ChordEntry, ChordEntryKind};
    use crate::input_engine::InputEngine;
    use crate::keycode::{KeyCode, ModifierState};

    /// 안마태 자판 + chord 강제 활성 (window=5000ms)
    fn engine_anmatae_chord(window_ms: u16) -> InputEngine {
        let mut config = Config::default();
        config.engine.korean.layout = "ko_3bul_anmatae".to_string();
        config.engine.korean.bidirectional_combine = Some(true);
        config.engine.korean.chord_window_ms = Some(window_ms);
        let mut e = InputEngine::new(&config);
        // 한국어 모드로 전환
        e.set_input_category(crate::config::InputCategory::Korean);
        e
    }

    /// chord 버퍼에 항목 목록을 직접 주입 후 flush해 commit을 얻는 헬퍼.
    /// `force_flush` 시뮬레이션 — 실제 키 경로를 거치지 않고 `apply_chord_entries를` 직접 테스트.
    fn flush_entries(engine: &mut InputEngine, entries: &[ChordEntry]) -> String {
        engine.apply_chord_entries(entries);
        // commit_buffer 내용 수집 후 초기화
        let out = engine.commit_str().to_string();
        engine.clear_commit();
        // preedit도 flush (음절 완성)
        if engine.is_composing() {
            engine.flush_preedit();
            let preedit_commit = engine.commit_str().to_string();
            engine.clear_commit();
            format!("{out}{preedit_commit}")
        } else {
            out
        }
    }

    fn entry(jamo: JamoEnum) -> ChordEntry {
        ChordEntry {
            kind: ChordEntryKind::Jamo(jamo),
            input_order: 0,
            meta: JamoMeta::default(),
        }
    }

    fn non_jamo_entry(c: char) -> ChordEntry {
        ChordEntry {
            kind: ChordEntryKind::NonJamo(c),
            input_order: 0,
            meta: JamoMeta::default(),
        }
    }

    // idle flush API 테스트 — chord_idle_flush_commit() + chord_pending_info()
    //
    // 참고: 실제 tokio::time::sleep 기반 idle flush 타이머는 integration 테스트
    // (unim-daemon 레벨)에서 검증해야 하므로, 여기선 엔진 레벨 API의 정합성을
    // 검증한다. sleep 없이 직접 push 후 chord_idle_flush_commit() 호출.

    /// idle-flush-cancel-on-focusout: `chord_idle_flush_commit()은` `FocusOut` 경로와 동일 구현.
    ///
    /// `reset_engine_and_capture_commit()에서` `chord_idle_flush_commit()` 먼저 호출 →
    /// commit 텍스트에 chord 결과 포함됨을 검증.
    #[test]
    fn idle_flush_cancel_on_focusout() {
        let mut e = engine_anmatae_chord(50);
        e.chord_buffer.push_jamo(JamoEnum::Cho(Cho::G), JamoMeta::default());
        e.chord_buffer.push_jamo(JamoEnum::Jung(Jung::A), JamoMeta::default());
        assert!(e.chord_pending_info().is_some());

        // chord_idle_flush_commit() = FocusOut 경로의 chord 처리와 동일 호출
        let commit = e.chord_idle_flush_commit();
        assert_eq!(commit.as_deref(), Some("가"), "FocusOut → chord flush → '가'");
        assert!(e.chord_pending_info().is_none(), "flush 후 pending 없음");
    }

    /// idle-flush-window-stable: 단일 윈도우 검증 — 두 번째 자모 push 후 epoch 불변
    ///
    /// 사용자 명세 "첫 타건 후 N ms": start 시점은 첫 자모에 고정.
    /// sliding window 아님 → 두 번째 자모가 와도 epoch 변화 없음.
    #[test]
    fn idle_flush_window_stable() {
        let mut e = engine_anmatae_chord(50);
        e.chord_buffer.push_jamo(JamoEnum::Cho(Cho::G), JamoMeta::default());
        let (epoch_after_first, _) = e.chord_pending_info().unwrap();

        // 두 번째 자모: epoch 변화 없어야 함 (단일 윈도우)
        e.chord_buffer.push_jamo(JamoEnum::Jung(Jung::A), JamoMeta::default());
        let (epoch_after_second, _) = e.chord_pending_info().unwrap();
        assert_eq!(
            epoch_after_first, epoch_after_second,
            "단일 윈도우: 두 번째 자모 후 epoch 불변 (sliding 아님)"
        );
        assert!(e.chord_epoch_valid(epoch_after_first), "동일 epoch 유효");
    }

    /// idle-flush-many-keys: ㄱ ㅎ ㅡ ㅣ push → `idle_flush_pending` → preedit='킈'
    ///
    /// 사용자 명세: 4개 자모 50ms 안 → 5번째 키 없어도 50ms 후 자동 '킈' preedit (commit 안 함).
    #[test]
    fn idle_flush_many_keys() {
        let mut e = engine_anmatae_chord(50);
        // 영역 정렬 적용: Cho, Cho, Jung, Jung
        e.chord_buffer.push_jamo(JamoEnum::Cho(Cho::G), JamoMeta::default());
        e.chord_buffer.push_jamo(JamoEnum::Cho(Cho::H), JamoMeta::default());
        e.chord_buffer.push_jamo(JamoEnum::Jung(Jung::Eu), JamoMeta::default());
        e.chord_buffer.push_jamo(JamoEnum::Jung(Jung::I), JamoMeta::default());
        assert!(e.chord_pending_info().is_some(), "4자모 대기 중");

        let (commit, preedit) = e.chord_idle_flush_pending();
        assert!(commit.is_none(), "모아쓰기 결과는 commit 안 함 (preedit 유지)");
        assert_eq!(preedit, "킈", "ㄱ+ㅎ+ㅡ+ㅣ → '킈' preedit");
    }

    // Phase 2 신규: 비자모 수용 + press_key 라우팅

    /// `chord_non_jamo_commit_with_jamo`:
    /// chord 활성 + 자모 + 비자모 혼합 `apply_chord_entries` → 자모 음절 + 비자모 commit 순서 검증.
    ///
    /// entries: [Jamo(ㄱ), Jamo(ㅏ), `NonJamo`('-')]
    /// 기대: "가-" (자모 음절 후 비자모 commit)
    #[test]
    fn chord_non_jamo_commit_with_jamo() {
        let mut e = engine_anmatae_chord(5000);
        let entries = vec![
            entry(JamoEnum::Cho(Cho::G)),
            entry(JamoEnum::Jung(Jung::A)),
            non_jamo_entry('-'),
        ];
        let result = flush_entries(&mut e, &entries);
        assert_eq!(result, "가-", "ㄱ+ㅏ+'-' → 가-");
    }

    /// `chord_non_jamo_only_commit`:
    /// chord 활성 + 비자모만 `apply_chord_entries` → 비자모 그대로 commit.
    #[test]
    fn chord_non_jamo_only_commit() {
        let mut e = engine_anmatae_chord(5000);
        let entries = vec![non_jamo_entry('a'), non_jamo_entry('b')];
        let result = flush_entries(&mut e, &entries);
        assert_eq!(result, "ab", "비자모만 → ab commit");
    }

    /// `chord_max_size_16_mixed`:
    /// 자모 8개 + 비자모 8개 = 16개 누적 후 17번째 → 즉시 flush.
    /// `CHORD_BUFFER_MAX=16` 검증.
    #[test]
    fn chord_max_size_16_mixed() {
        use crate::input_engine::chord_buffer::ChordBuffer;
        let mut buf = ChordBuffer::new(5000);
        for _ in 0..8 {
            assert!(buf.push_jamo(JamoEnum::Cho(Cho::G), JamoMeta::default()).is_none());
        }
        for _ in 0..8 {
            assert!(buf.push_non_jamo('x').is_none());
        }
        assert_eq!(buf.len(), 16, "16개 누적 확인");
        // 17번째 push → MAX flush
        let r = buf.push_jamo(JamoEnum::Cho(Cho::H), JamoMeta::default());
        assert!(r.is_some(), "17번째 → MAX flush");
        assert_eq!(r.unwrap().len(), 17, "flush 결과 17개");
        assert_eq!(buf.len(), 0);
    }

    // Phase 3 신규: chord_compose 통합 — 시나리오 1-7 + 분기 직접 테스트

    /// `phase3_scenario_7_kkya`:
    /// 4키 [Cho(ㄱ), Cho(ㄱ), Jung(ㅏ), Jung(ㅏ)] → 모아쓰기 결합 실패 (ㅏ+ㅏ 조합 없음).
    /// 사용자 명세 v4 후속: Case B 는 fallback commit 대신 sequential push (composer
    /// inline retry) → 일반 결합 규칙으로 점진 처리. 결과는 composer 의존.
    /// 검증: 빈 결과 아님 + 입력 자모 흔적이 commit/preedit 어딘가에 남음.
    #[test]
    fn phase3_scenario_7_kkya() {
        let mut e = engine_anmatae_chord(5000);
        let entries = vec![
            ChordEntry { kind: ChordEntryKind::Jamo(JamoEnum::Cho(Cho::G)), input_order: 0, meta: JamoMeta::default() },
            ChordEntry { kind: ChordEntryKind::Jamo(JamoEnum::Cho(Cho::G)), input_order: 1, meta: JamoMeta::default() },
            ChordEntry { kind: ChordEntryKind::Jamo(JamoEnum::Jung(Jung::A)), input_order: 2, meta: JamoMeta::default() },
            ChordEntry { kind: ChordEntryKind::Jamo(JamoEnum::Jung(Jung::A)), input_order: 3, meta: JamoMeta::default() },
        ];
        e.apply_chord_entries(&entries);
        let preedit = e.preedit_str().to_string();
        let committed = e.commit_str().to_string();
        let combined = format!("{committed}{preedit}");
        // sequential push 결과: composer 가 점진 결합/분리 → ㄱ/ㄲ/ㅏ 흔적 + 빈 결과 아님.
        assert!(!combined.is_empty(), "시나리오7: 입력 흔적 남음 (combined='{combined}')");
        assert!(
            combined.contains('ㄱ') || combined.contains('ㄲ') || combined.contains('가'),
            "시나리오7: 초성 ㄱ/ㄲ/가 흔적 (실제='{combined}')"
        );
        assert!(
            combined.contains('ㅏ') || combined.contains('가'),
            "시나리오7: 중성 ㅏ 흔적 (실제='{combined}')"
        );
    }

    /// `phase3_single_non_jamo_commit`:
    /// 1키 [`NonJamo`('-')] → 1키 분기 → `flush_preedit` + commit "-".
    #[test]
    fn phase3_single_non_jamo_commit() {
        let mut e = engine_anmatae_chord(5000);
        let entries = vec![
            ChordEntry { kind: ChordEntryKind::NonJamo('-'), input_order: 0, meta: JamoMeta::default() },
        ];
        e.apply_chord_entries(&entries);
        let committed = e.commit_str().to_string();
        let preedit = e.preedit_str().to_string();
        assert_eq!(committed, "-", "1키 비자모: '-' commit");
        assert_eq!(preedit, "", "1키 비자모: preedit 비어있음");
    }

    /// `phase3_keui_regression`:
    /// 4키 [Cho(ㄱ), Cho(ㅎ), Jung(ㅡ), Jung(ㅣ)] → `chord_compose` → "킈".
    /// `idle_flush_many_keys` 와 동일 시나리오를 `apply_chord_entries` 직접 경로로 검증.
    #[test]
    fn phase3_keui_regression() {
        let mut e = engine_anmatae_chord(5000);
        let entries = vec![
            ChordEntry { kind: ChordEntryKind::Jamo(JamoEnum::Cho(Cho::G)), input_order: 0, meta: JamoMeta::default() },
            ChordEntry { kind: ChordEntryKind::Jamo(JamoEnum::Cho(Cho::H)), input_order: 1, meta: JamoMeta::default() },
            ChordEntry { kind: ChordEntryKind::Jamo(JamoEnum::Jung(Jung::Eu)), input_order: 2, meta: JamoMeta::default() },
            ChordEntry { kind: ChordEntryKind::Jamo(JamoEnum::Jung(Jung::I)), input_order: 3, meta: JamoMeta::default() },
        ];
        e.apply_chord_entries(&entries);
        let preedit = e.preedit_str().to_string();
        // inject_to_preedit=true → "킈" preedit (음절 형성)
        assert_eq!(preedit, "킈", "phase3 keui 회귀: preedit '킈'");
        assert_eq!(e.commit_str(), "", "phase3 keui 회귀: commit 비어있음");
    }

    /// 모아치기로 만든 합쳐지지 않는 "모음+받침" 낱자열(ㅏㄱ)은 flush 에서 사라지지 않고,
    /// 이어지는 chord(새 음절)가 시작돼도 직전 낱자열이 입력 순서대로 먼저 확정된다.
    #[test]
    fn chord_lone_jung_jong_run_is_not_lost() {
        let mut e = engine_anmatae_chord(5000);
        let first = flush_entries(
            &mut e,
            &[entry(JamoEnum::Jung(Jung::A)), entry(JamoEnum::Jong(Jong::G))],
        );
        assert_eq!(first, "ㅏㄱ", "낱자열 flush");

        // 두 chord 를 연달아: "ㅏㄱ" 다음에 "가" — 앞 낱자열이 뒤 음절에 먹히지 않는다.
        let mut e = engine_anmatae_chord(5000);
        e.apply_chord_entries(&[entry(JamoEnum::Jung(Jung::A)), entry(JamoEnum::Jong(Jong::G))]);
        e.apply_chord_entries(&[entry(JamoEnum::Cho(Cho::G)), entry(JamoEnum::Jung(Jung::A))]);
        let mut out = e.commit_str().to_string();
        e.clear_commit();
        e.flush_preedit();
        out.push_str(e.commit_str());
        assert_eq!(out, "ㅏㄱ가");
    }

    // 묶음 병합·유실 방지 (2026-12 안마태 모아치기 시나리오 시험 결함 1·2 회귀)
    // 실제 시간 창(30ms)을 쓰고, 묶음 사이에는 데몬 idle 타이머처럼 chord_idle_flush_pending 을 부른다.

    const W: u16 = 30;

    /// 키를 누르고 확정분을 out 에 모은다.
    fn tap(e: &mut InputEngine, out: &mut String, c: char) {
        let (k, shift) = match c {
            'f' => (KeyCode::F, false), 'j' => (KeyCode::J, false), 'i' => (KeyCode::I, false),
            't' => (KeyCode::T, false), 'g' => (KeyCode::G, false), 'k' => (KeyCode::K, false),
            'm' => (KeyCode::M, false), 'e' => (KeyCode::E, false), 'y' => (KeyCode::Y, false),
            'b' => (KeyCode::B, false), 'v' => (KeyCode::V, false), 'd' => (KeyCode::D, false),
            'x' => (KeyCode::X, false), '.' => (KeyCode::Period, false), '/' => (KeyCode::Slash, false),
            '-' => (KeyCode::Minus, false), ' ' => (KeyCode::Space, false),
            _ => panic!("{c}"),
        };
        let cfg = Config::default();
        let _ = e.press_key(k, ModifierState { shift, ..Default::default() }, &cfg);
        out.push_str(e.commit_str());
        e.clear_commit();
    }

    /// 한 묶음(창 안)을 치고 창이 끝난 뒤 idle flush 까지.
    fn chord(e: &mut InputEngine, out: &mut String, keys: &str) {
        for c in keys.chars() {
            tap(e, out, c);
        }
        std::thread::sleep(std::time::Duration::from_millis(u64::from(W) + 15));
        let (c, _) = e.chord_idle_flush_pending();
        if let Some(c) = c {
            out.push_str(&c);
        }
    }

    fn finish(e: &mut InputEngine, out: &mut String) -> String {
        if let Some(t) = e.chord_idle_flush_commit() {
            out.push_str(&t);
        }
        e.flush_preedit();
        out.push_str(e.commit_str());
        e.clear_commit();
        out.clone()
    }

    /// [ㄷㅏ] 다음 [ᆯᆨ] → 닭 (초성+중성 앞 음절에 종성 병합), BS → 달.
    #[test]
    fn merge_jong_then_backspace() {
        let mut e = engine_anmatae_chord(W);
        let mut out = String::new();
        chord(&mut e, &mut out, "dj");
        chord(&mut e, &mut out, ".v");
        assert_eq!(e.preedit_str(), "닭");
        let _ = e.press_key(KeyCode::Backspace, ModifierState::default(), &Config::default());
        assert_eq!(e.preedit_str(), "달");
    }

    /// [ㄱ] 다음 [ㅎㅏ] → ㄱ하 (초성이 든 묶음은 새 음절).
    #[test]
    fn no_merge_when_chord_has_cho() {
        let mut e = engine_anmatae_chord(W);
        let mut out = String::new();
        chord(&mut e, &mut out, "f");
        chord(&mut e, &mut out, "tj");
        assert_eq!(finish(&mut e, &mut out), "ㄱ하");
    }

    /// 창 경계에 걸친 빠른 겹쳐치기: [ㅇㅏ] ᆫ|ㄴ [ㅕᆼ] → 안녕 (ᆫ·ㄴ 유실 회귀).
    #[test]
    fn rollover_across_window_keeps_jamo() {
        let mut e = engine_anmatae_chord(W);
        let mut out = String::new();
        chord(&mut e, &mut out, "gj");
        // ᆫ 이 새 창을 열고 ㄴ 이 같은 창에 들어온다 — {ᆫ, ㄴ} 묶음.
        chord(&mut e, &mut out, "me");
        chord(&mut e, &mut out, "yb");
        assert_eq!(finish(&mut e, &mut out), "안녕");
    }

    /// 단일 키 preview 가 양방향 역순 결합(ㅎ+ㄱ→ㅋ)을 만든 뒤 묶음으로 바뀌어도 앞 ㅎ 이 남는다.
    #[test]
    fn single_key_bidir_combine_undo_restores_prior() {
        let mut e = engine_anmatae_chord(W);
        let mut out = String::new();
        chord(&mut e, &mut out, "t");
        chord(&mut e, &mut out, "fj");
        assert_eq!(finish(&mut e, &mut out), "ㅎ가");
    }

    /// 비자모가 섞인 묶음(Case C)에서 초성+종성 자모가 사라지지 않는다.
    #[test]
    fn case_c_cho_jong_with_non_jamo_not_lost() {
        let mut e = engine_anmatae_chord(5000);
        let mut out = String::new();
        tap(&mut e, &mut out, 'f');
        tap(&mut e, &mut out, 'v');
        tap(&mut e, &mut out, '-');
        tap(&mut e, &mut out, ' ');
        let got = finish(&mut e, &mut out);
        assert!(got.starts_with("ㄱㄱ-"), "got {got:?}");
    }

    /// 3종성 겹받침(ᆯᆮᇂ → ㄾ) 묶음 뒤 Backspace 가 음절 전체를 지우지 않는다.
    #[test]
    fn backspace_on_triple_jong_keeps_syllable() {
        let mut e = engine_anmatae_chord(5000);
        let mut out = String::new();
        for c in "tj.x/".chars() {
            tap(&mut e, &mut out, c);
        }
        assert_eq!(e.preedit_str(), "핥");
        let _ = e.press_key(KeyCode::Backspace, ModifierState::default(), &Config::default());
        assert_eq!(e.preedit_str(), "할");
    }
}
