//! 모음 끌어오기 — 자판 명세 v4 `supports_vowel_pull` (순아래 두벌식).
//!
//! 규칙(`_workspace/keymap-schema-v4-draft.md` §1·§4):
//! - 받침 X + 첫소리 X + 모음 V 뒤에 **같은 V 를 한 번 더** 치면 두 X 를 쌍초성 하나로 합친다
//!   (`ㅎㅏㄱㄱㅛㅛ` = 하꾜, `ㅂㅏㄷㄷㅏㅏ` = 바따, `ㅎㅏㄹㄱㄱㅏㅏ` = 할까).
//! - 대상 X 는 활성 조합에 `X+X=쌍초성` 이 있는 자음(`vowel_pull_targets`).
//! - 반복 판정은 "방금 넣은 모음과 같은 키이고 그 모음이 아직 겹모음이 안 된 단모음"일 때만.
//! - 끌어온 직후 ⌫ 는 끌어오기를 되돌린다(하꾜 → 학교). 끌어온 직후 같은 모음을 또 치면
//!   (`stretch_cancel`, 기본 켜짐) 끌어오기를 되돌리고 반복 모음 둘을 살린다(축구ㅜㅜ).
//! - 연타로 만든 쌍초성 하나만 조합 중일 때 Space 를 치면(홀로 쌍자음 풀어쓰기, 자판 명세
//!   `unpack_lone_double_on_space` 와 사용자 설정이 정한다) 낱자음 둘로 풀어 확정한다
//!   (`ㄱㄱ` + Space = `ㄱㄱ `). 끌어오기와 무관하게 세벌식에서도 동작한다.
//! - Shift 로 친 자음·이미 끌어온 쌍자음은 X 로 보지 않는다(입력 이력 `JamoOrigin`).
//!
//! # 구현
//! 낱말 경계(확정·리셋·Space 등) 뒤 친 키를 `run_keys` 로 기억한다. 끌어오기는 키열을
//! `[.., X, X, V]` → `[.., XX(Pulled), V]` 로 고쳐 쓴 뒤 처음부터 다시 조합하는 것이다.
//! 같은 조합기로 다시 돌리므로 도깨비불·겹받침 규칙이 표준 두벌식과 똑같이 적용된다
//! (`하 + ㄲ + ㅛ` = 하꾜, `한 + ㅉ + ㅗ` = 한쪼).
//!
//! 단어 모드는 낱말 전체가 preedit 에 있으므로 그 안에서 끝난다. 음절 모드는 앞 음절이
//! 이미 앱에 확정돼 있어 "앞에서 n 글자 지우고 다시 넣기"가 필요하다. 그 개수는
//! [`HangulInputContext::take_pull_retract`] 로 엔진이 가져간다. 엔진이 교체 통로를 쓸 수
//! 있다고 알리지 않으면(`retract_allowed == false`) 확정 글자에 닿는 끌어오기는 하지 않는다.

use super::{ComposerType, HangulInputContext};
use crate::hangul::composer::{HangulComposer, JamoMeta, JamoOrigin};
use crate::hangul::composer_with_2bul::HangulComposer2Bul;
use crate::hangul::jamo::{Cho, JamoEnum, Jung};
use crate::unim_log;

/// 한 run 에서 기억하는 키 수 상한. 넘으면 run 을 버린다(그 낱말에서는 끌어오기 없음).
const RUN_KEYS_MAX: usize = 48;

type Key = (JamoEnum, JamoMeta);

/// 모음 끌어오기 상태.
#[derive(Debug)]
pub(super) struct VowelPull {
    /// 끌어오기 대상 `(X, 쌍초성)`. 비어 있으면 기능 꺼짐.
    targets: Vec<(Cho, Cho)>,
    /// 끌어온 직후 같은 모음을 또 치면 되돌리고 모음 둘을 살린다.
    stretch_cancel: bool,
    /// 홀로 쌍자음 풀어쓰기 대상 `(X, 쌍초성)`. 끌어오기 능력과 무관하게 활성 조합에서 구한다.
    /// 비어 있으면 풀어쓰기는 꺼진 것으로 본다.
    unpack_targets: Vec<(Cho, Cho)>,
    /// 자판 명세의 풀어쓰기 기본값(`unpack_lone_double_on_space`).
    unpack_layout_default: bool,
    /// 사용자 설정: `None` = 자판 명세를 따름, `Some(on)` = 켬/끔 강제.
    unpack_override: Option<bool>,
    /// 낱말 경계(Space·Enter·리셋) 뒤 앱에 글자가 확정됐는지. `reset_run` 은 지우지 않는다
    /// (⌫ 로 run 을 버려도 앞 음절은 화면에 남아 있다).
    text_since_boundary: bool,
    /// 호스트(엔진·입력 칸)가 정하는 조건.
    host: PullHost,
    /// 낱말 경계 뒤 친 키.
    run_keys: Vec<Key>,
    /// 이 run 에서 앱으로 확정된 글자(음절 모드). 단어 모드에서는 비어 있다.
    run_committed: String,
    /// 방금 끌어왔을 때 그 전 키열(끌어오기를 부른 모음은 빠짐)과 반복 모음.
    last_pull: Option<LastPull>,
    /// 엔진이 가져갈 "확정된 앞 글자 중 지울 개수".
    pending_retract: usize,
}

/// 끌어오기를 허용·정지하는 호스트 쪽 조건.
#[derive(Debug, Default)]
struct PullHost {
    /// 엔진이 확정된 앞 글자를 지우고 다시 넣을 수 있는지.
    retract_allowed: bool,
    /// 비밀번호·PIN 칸 등에서 잠시 끔.
    suspended: bool,
}

#[derive(Debug, Clone)]
struct LastPull {
    before: Vec<Key>,
    vowel: Jung,
    vowel_meta: JamoMeta,
}

impl Default for VowelPull {
    /// `stretch_cancel` 기본값은 설정(`VowelPullConfig`)과 같이 켜짐이다.
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl VowelPull {
    pub(super) fn new(targets: Vec<(Cho, Cho)>) -> Self {
        Self {
            targets,
            stretch_cancel: true,
            unpack_targets: Vec::new(),
            unpack_layout_default: false,
            unpack_override: None,
            text_since_boundary: false,
            host: PullHost::default(),
            run_keys: Vec::new(),
            run_committed: String::new(),
            last_pull: None,
            pending_retract: 0,
        }
    }

    fn active(&self) -> bool {
        !self.targets.is_empty() && !self.host.suspended
    }

    fn double_of(&self, x: Cho) -> Option<Cho> {
        self.targets.iter().find(|(a, _)| *a == x).map(|(_, d)| *d)
    }

    /// 풀어쓰기를 지금 시도할 수 있는지(대상 조합이 있고, 설정이 켜졌고, 일시 정지가 아님).
    fn unpack_on(&self) -> bool {
        !self.unpack_targets.is_empty()
            && !self.host.suspended
            && self.unpack_override.unwrap_or(self.unpack_layout_default)
    }

    fn unpack_double_of(&self, x: Cho) -> Option<Cho> {
        self.unpack_targets.iter().find(|(a, _)| *a == x).map(|(_, d)| *d)
    }

    /// run 을 버린다(낱말 경계). 엔진이 아직 가져가지 않은 지울 개수는 남긴다.
    pub(super) fn reset_run(&mut self) {
        self.run_keys.clear();
        self.run_committed.clear();
        self.last_pull = None;
    }
}

/// 두 문자열의 공통 앞부분 글자 수.
fn common_prefix_chars(a: &str, b: &str) -> usize {
    a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count()
}

impl HangulInputContext {
    /// 모음 끌어오기가 이 컨텍스트에서 켜져 있는지(자판 능력 기준, 일시 정지와 무관).
    #[must_use]
    pub fn vowel_pull_enabled(&self) -> bool {
        !self.pull.targets.is_empty()
    }

    /// 늘여쓰기 되돌리기(`stretch_cancel`) 설정값.
    #[must_use]
    pub fn vowel_pull_stretch_cancel(&self) -> bool {
        self.pull.stretch_cancel
    }

    /// 사용자 설정을 넣는다. `stretch_cancel`: 끌어온 직후 같은 모음을 또 치면 되돌림.
    pub fn set_vowel_pull_stretch_cancel(&mut self, on: bool) {
        self.pull.stretch_cancel = on;
    }

    /// 홀로 쌍자음 풀어쓰기를 컨텍스트에 넣는다. `targets`: 활성 조합의 `(X, XX)`,
    /// `layout_default`: 자판 명세 기본값. 컨텍스트를 만들 때 한 번 부른다.
    pub(super) fn set_unpack_lone_double_spec(&mut self, targets: Vec<(Cho, Cho)>, layout_default: bool) {
        self.pull.unpack_targets = targets;
        self.pull.unpack_layout_default = layout_default;
    }

    /// 사용자 설정(`engine.korean.unpack_lone_double`). `None` = 자판 명세를 따름,
    /// `Some(true)` = 켬, `Some(false)` = 끔.
    #[must_use]
    pub fn unpack_lone_double_override(&self) -> Option<bool> {
        self.pull.unpack_override
    }

    /// 사용자 설정을 넣는다. 자판에 대상 조합이 없으면 켬이어도 풀어쓰지 않는다.
    pub fn set_unpack_lone_double_override(&mut self, value: Option<bool>) {
        self.pull.unpack_override = value;
    }

    /// 이 자판(활성 조합)에 홀로 쌍자음 풀어쓰기 대상 조합이 있는지. 설정 화면이 항목을 보일지
    /// 정하는 데 쓴다.
    #[must_use]
    pub fn unpack_lone_double_available(&self) -> bool {
        !self.pull.unpack_targets.is_empty()
    }

    /// 자판 명세와 사용자 설정을 합친 현재 유효값(대상 조합 유무 포함, 일시 정지는 보지 않음).
    #[must_use]
    pub fn unpack_lone_double_effective(&self) -> bool {
        self.unpack_lone_double_available()
            && self.pull.unpack_override.unwrap_or(self.pull.unpack_layout_default)
    }

    /// Space 직전에 부른다. 같은 자음 X 를 연타해 만든 쌍초성 하나만 조합 중이면(모음·받침 없음,
    /// 이 낱말에 다른 글자 없음) 조합을 버리고 낱자음 X 둘을 `committed` 에 붙인 뒤 `true`.
    ///
    /// 끌어오기가 켜진 두벌식은 입력 키열(`run_keys`)로, 그 밖의 자판(세벌식 등)은 조합기 큐로
    /// 판정한다. Shift 등으로 한 키에 친 쌍자음, 받침 쌍자음, 앞 글자가 붙은 경우는 건드리지
    /// 않는다. 포커스 이탈·리셋 경로는 부르지 않으므로 그쪽 확정은 그대로 쌍자음이다.
    pub fn unpack_lone_double(&mut self) -> bool {
        if !self.pull.unpack_on() {
            return false;
        }
        if self.pull.text_since_boundary
            || !self.pull.run_committed.is_empty()
            || !self.word_buffer.is_empty()
            || !self.chord_input_order.is_empty()
        {
            return false;
        }
        let lone = if self.pull.active() && self.composer_type == ComposerType::TwoBul {
            self.lone_double_by_run_keys()
        } else {
            self.lone_double_by_queue()
        };
        let Some(x) = lone else {
            return false;
        };
        let (_, single) = self.pull_simulate(&[(JamoEnum::Cho(x), JamoMeta::default())]);
        if single.chars().count() != 1 {
            return false;
        }
        self.chord_input_order.clear();
        self.pull.reset_run();
        self.composer.clear_queues_synced();
        self.composer.clear_jamo();
        self.preedit.clear();
        self.word_keys.clear();
        self.committed.push_str(&single);
        self.committed.push_str(&single);
        unim_log!("CONTEXT", "unpack_lone_double: 홀로 쌍초성 → Space 로 낱자음 둘 확정");
        true
    }

    /// 끌어오기 두벌식: 입력 키열이 정확히 같은 홑자음 둘(둘 다 Shift 없이)이고 조합 중인
    /// 글자가 그 쌍초성 하나뿐이면 홑자음 X.
    fn lone_double_by_run_keys(&self) -> Option<Cho> {
        let keys = &self.pull.run_keys;
        if keys.len() != 2 {
            return None;
        }
        let ((a, am), (b, bm)) = (keys[0], keys[1]);
        let (JamoEnum::Cho(x), JamoEnum::Cho(y)) = (a, b) else {
            return None;
        };
        if x != y || am.origin != JamoOrigin::Plain || bm.origin != JamoOrigin::Plain {
            return None;
        }
        let xx = self.pull.unpack_double_of(x)?;
        self.only_current_cho_is(xx).then_some(x)
    }

    /// 그 밖의 자판: 조합기 큐가 정확히 `[Cho(X), Cho(X)]` 이고 조합 중인 초성이 쌍초성이면 X.
    /// Shift 로 한 키에 친 쌍자음(큐에 쌍자음 하나)이나 종성 쌍자음은 이 모양이 아니다.
    fn lone_double_by_queue(&mut self) -> Option<Cho> {
        let q = self.composer.jamo_queue();
        if q.len() != 2 {
            return None;
        }
        let (JamoEnum::Cho(x), JamoEnum::Cho(y)) = (q[0], q[1]) else {
            return None;
        };
        if x != y {
            return None;
        }
        // 두 키 모두 Shift 없이 친 홑자음이어야 한다(Shift 자리에 홑자음을 둔 사용자 자판 배제).
        // `lone_double_by_run_keys` 와 같은 기준이다.
        let metas = self.composer.queued_metas();
        if metas.len() != 2 || metas.iter().any(|m| m.origin != JamoOrigin::Plain) {
            return None;
        }
        let xx = self.pull.unpack_double_of(x)?;
        self.only_current_cho_is(xx).then_some(x)
    }

    /// 조합 중인 글자가 초성 `cho` 하나뿐인지(중성·종성 없음).
    fn only_current_cho_is(&self, cho: Cho) -> bool {
        self.composer.get_current_cho() == Some(cho)
            && self.composer.get_current_jung().is_none()
            && self.composer.get_current_jong().is_none()
    }

    /// 낱말 경계(Space·Enter·리셋)를 알린다. 홀로 쌍초성 풀어쓰기의 "앞 글자 없음" 판정용.
    ///
    /// 규칙(`text_since_boundary`): 엔진이 앱에 글자를 확정하면 `true`(`note_text_committed`),
    /// 명시적 경계 키·엔진 리셋·칸 용도 변경이면 `false`(`note_word_boundary`). 조합을 확정 없이
    /// 버리는 `clear()` 나 확정할 것이 없는 flush 는 값을 바꾸지 않는다.
    pub(super) fn pull_note_boundary(&mut self) {
        self.pull.text_since_boundary = false;
    }

    /// 조합기를 거치지 않고 확정된 글자(기호 등)를 알린다.
    pub(super) fn pull_note_text(&mut self) {
        self.pull.text_since_boundary = true;
    }

    /// 엔진이 낱말 경계 키(Space·Enter·Tab·Esc)를 처리했음을 알린다. 조합 여부와 무관하다.
    pub fn note_word_boundary(&mut self) {
        self.pull_note_boundary();
    }

    /// 엔진이 조합기를 거치지 않고 글자를 확정했음을 알린다(기호·숫자).
    pub fn note_text_committed(&mut self) {
        self.pull_note_text();
    }

    /// 확정된 앞 글자 교체 허용 여부(컨텍스트를 다시 만들 때 옮겨 담는 데 쓴다).
    #[must_use]
    pub fn vowel_pull_retract_allowed(&self) -> bool {
        self.pull.host.retract_allowed
    }

    /// 엔진이 확정된 앞 글자를 지우고 다시 넣을 수 있는지 알린다(교체 통로가 있는 프런트).
    pub fn set_vowel_pull_retract_allowed(&mut self, on: bool) {
        self.pull.host.retract_allowed = on;
        if !on {
            self.pull.pending_retract = 0;
        }
    }

    /// 비밀번호·PIN 칸 등에서 끌어오기를 멈추고 기억한 키열을 버린다.
    ///
    /// 상태가 실제로 바뀔 때만 키열을 버린다(같은 칸 용도가 거듭 와도 진행 중 낱말은 살린다).
    pub fn set_vowel_pull_suspended(&mut self, on: bool) {
        if self.pull.host.suspended == on {
            return;
        }
        self.pull.host.suspended = on;
        self.pull.reset_run();
        self.pull.pending_retract = 0;
    }

    /// 끌어오기·되돌리기가 앞에서 지워야 할 확정 글자 수를 가져간다(가져가면 0).
    ///
    /// 0 이 아니면 엔진은 이번 키의 `get_committed()` 를 넣기 **전에** 앱에서 그만큼 지워야 한다.
    pub fn take_pull_retract(&mut self) -> usize {
        std::mem::take(&mut self.pull.pending_retract)
    }

    /// 키 하나를 정상 조합한 뒤 run 에 기록. `committed_before` 는 조합 전 `committed` 길이(바이트).
    pub(super) fn pull_note_key(&mut self, jamo: JamoEnum, meta: JamoMeta, committed_before: usize) {
        // 앞 글자 유무는 풀어쓰기 판정에 쓰이므로 끌어오기가 꺼진 자판(세벌식 등)에서도 센다.
        let added = self.committed.get(committed_before..).unwrap_or("");
        let syllable_committed = !added.is_empty();
        self.pull.text_since_boundary |= syllable_committed;
        if !self.pull.active() {
            return;
        }
        self.pull.run_keys.push((jamo, meta));
        self.pull.run_committed.push_str(added);
        if self.pull.run_keys.len() > RUN_KEYS_MAX {
            self.pull.reset_run();
            return;
        }
        // 음절 모드에서 음절이 확정될 때마다 키열 재생이 화면과 맞는지 본다. ⌫ 뒤 자음이
        // 이어지면(학ㄱ + ㄱ) 어긋날 수 있는데, 늦게 알면 그 낱말의 끌어오기가 다 막힌다.
        if syllable_committed && !self.accumulate_word {
            let shown = format!("{}{}", self.pull.run_committed, self.get_preedit_display());
            let (c, p) = self.pull_simulate(&self.pull.run_keys);
            if format!("{c}{p}") != shown {
                unim_log!("CONTEXT", "vowel_pull: run 추적 어긋남 → 지금 음절부터 다시 셈");
                self.pull_resync();
            }
        }
    }

    /// ⌫ 가 조합을 하나 지운 뒤 run 을 맞춘다. 조합이 다 비면(앱 글자를 지우는 단계) run 을 버린다.
    pub(super) fn pull_note_backspace(&mut self) {
        if !self.pull.active() {
            return;
        }
        self.pull.last_pull = None;
        if self.accumulate_word {
            if self.word_keys.len() <= RUN_KEYS_MAX {
                self.pull.run_keys = self.word_keys.clone();
            } else {
                self.pull.reset_run();
            }
            return;
        }
        if !self.composer.is_compose() {
            self.pull.reset_run();
            return;
        }
        // 도깨비불로 넘어간 자음을 ⌫ 로 지우면(학교 → 학ㄱ) 키열 재생(핚)과 화면이 잠시
        // 어긋난다. 모음이 붙으면(학교) 다시 맞으므로 여기서는 키 하나만 뺀다. 끝내 어긋난
        // 채로 끌어오기를 시도하면 `pull_rewrite` 가 건너뛰고 다시 맞춘다.
        self.pull.run_keys.pop();
    }

    /// 추적이 어긋났을 때 지금 조합 상태부터 다시 센다. 확정된 앞 글자는 run 에서 뗀다.
    fn pull_resync(&mut self) {
        self.pull.last_pull = None;
        self.pull.run_committed.clear();
        if self.accumulate_word {
            if self.word_keys.len() <= RUN_KEYS_MAX {
                self.pull.run_keys = self.word_keys.clone();
            } else {
                self.pull.run_keys.clear();
            }
            return;
        }
        // 음절 모드: 조합기 큐가 지금 음절의 키다(Shift 이력은 잃는다 → Plain 으로 본다.
        // 큐에 남는 Shift 겹자음은 쌍자음 자모라 끌어오기 대상 X 가 아니다).
        self.pull.run_keys = self
            .composer
            .jamo_queue()
            .iter()
            .map(|&j| (j, JamoMeta::default()))
            .collect();
    }

    /// 끌어온 직후 ⌫ 면 끌어오기를 되돌린다(하꾜 → 학교). 처리했으면 `true`.
    pub(super) fn pull_try_backspace(&mut self) -> bool {
        if !self.pull.active() {
            return false;
        }
        let Some(lp) = self.pull.last_pull.take() else {
            return false;
        };
        self.pull_rewrite(lp.before, "undo")
    }

    /// 들어온 자모가 끌어오기(또는 그 되돌리기)를 일으키면 처리하고 `true`.
    #[allow(clippy::many_single_char_names, reason = "좌표·크기(x·y·w·h)와 짧은 수식 변수는 관례 이름이 더 읽기 쉽다")]
    pub(super) fn pull_try_vowel(&mut self, jamo: JamoEnum, meta: JamoMeta) -> bool {
        if !self.pull.active() || self.composer_type != ComposerType::TwoBul {
            return false;
        }
        let last = self.pull.last_pull.take();
        let JamoEnum::Jung(v) = jamo else {
            return false;
        };

        // 늘여쓰기: 끌어온 직후 같은 모음 → 끌어오기를 되돌리고 반복 모음 둘을 다 살린다.
        if let Some(lp) = last {
            if lp.vowel == v && self.pull.stretch_cancel {
                let mut keys = lp.before;
                keys.push((JamoEnum::Jung(lp.vowel), lp.vowel_meta));
                keys.push((jamo, meta));
                if self.pull_rewrite(keys, "stretch") {
                    return true;
                }
            }
            // 끌어온 뒤 키열은 `[.., XX, V]` 라 아래 판정에 걸리지 않는다 → 평소대로.
            return false;
        }

        let keys = &self.pull.run_keys;
        let n = keys.len();
        if n < 3 {
            return false;
        }
        let (a, am) = keys[n - 3];
        let (b, bm) = keys[n - 2];
        let (c, cm) = keys[n - 1];
        let (JamoEnum::Cho(x), JamoEnum::Cho(y), JamoEnum::Jung(w)) = (a, b, c) else {
            return false;
        };
        // 자음 둘과 모음 둘 모두 Shift 없이 친 키여야 한다(Shift+O/P 의 ㅒ·ㅖ 반복은 대상 아님).
        let all_plain = [am, bm, cm, meta]
            .iter()
            .all(|m| m.origin == JamoOrigin::Plain);
        if x != y || w != v || !all_plain {
            return false;
        }
        let Some(xx) = self.pull.double_of(x) else {
            return false;
        };
        // 지금 음절이 정확히 "첫소리 X + 단모음 V" 여야 한다(겹모음이 됐거나 받침이 붙었으면 아님).
        let composing_ok = self.composer.get_current_cho() == Some(x)
            && self.composer.get_current_jung() == Some(v)
            && self.composer.get_current_jong().is_none()
            && self.composer.jamo_queue().len() == 2;
        if !composing_ok {
            return false;
        }
        // 첫 X 는 앞 음절의 받침이어야 한다. `ㄱㄱ`(=ㄲ 단독 초성) 뒤 `ㄱㅏㅏ` 처럼 받침이 아닌
        // X 를 쪼개면 안 된다.
        let (pc, pp) = self.pull_simulate(&self.pull.run_keys[..n - 2]);
        let has_final = format!("{pc}{pp}")
            .chars()
            .last()
            .is_some_and(|ch| ('가'..='힣').contains(&ch) && !(ch as u32 - 0xAC00).is_multiple_of(28));
        if !has_final {
            return false;
        }

        let before = self.pull.run_keys.clone();
        let mut new_keys: Vec<Key> = before[..n - 3].to_vec();
        new_keys.push((
            JamoEnum::Cho(xx),
            JamoMeta {
                origin: JamoOrigin::Pulled,
                ..am
            },
        ));
        new_keys.push((JamoEnum::Jung(v), cm));
        if self.pull_rewrite(new_keys, "pull") {
            self.pull.last_pull = Some(LastPull {
                before,
                vowel: v,
                vowel_meta: meta,
            });
            return true;
        }
        false
    }

    /// 키열을 같은 조합 규칙으로 처음부터 돌린 결과 `(확정, preedit)`. 실제 상태는 건드리지 않는다.
    fn pull_simulate(&self, keys: &[Key]) -> (String, String) {
        let mut composer = HangulComposer2Bul::new();
        composer.combined_jamo().clone_from(self.composer.get_combined_jamo());
        let mut scratch = HangulInputContext::new(ComposerType::TwoBul);
        scratch.composer = Box::new(composer);
        for &(j, m) in keys {
            scratch.compose_and_route(j, m);
        }
        (scratch.committed, scratch.preedit)
    }

    /// 지금 run 을 `new_keys` 로 고쳐 쓴다. 지금 화면이 run 을 다시 돌린 결과와 다르면(추적이
    /// 어긋남) 하지 않는다. 음절 모드에서 확정 글자를 지워야 하는데 교체 통로가 없어도 하지 않는다.
    fn pull_rewrite(&mut self, new_keys: Vec<Key>, why: &str) -> bool {
        let shown = format!("{}{}", self.pull.run_committed, self.get_preedit_display());
        let (oc, op) = self.pull_simulate(&self.pull.run_keys);
        // 단어 모드의 word_buffer 와 음절 모드의 확정분은 모두 simulate 의 확정 쪽으로 나온다.
        if format!("{oc}{op}") != shown {
            unim_log!("CONTEXT", "vowel_pull {}: run 추적 어긋남 → 건너뛰고 다시 맞춤", why);
            self.pull_resync();
            return false;
        }

        if self.accumulate_word {
            // 단어 모드: 낱말이 통째로 preedit 에 있다 → 키열을 바꿔 다시 돌린다.
            self.word_keys = new_keys.clone();
            self.composer.clear_queues_synced();
            self.composer.clear_jamo();
            self.word_buffer.clear();
            self.preedit.clear();
            for &(j, m) in &new_keys {
                self.compose_and_route(j, m);
            }
            self.pull.run_keys = new_keys;
            if self.pull.run_keys.len() > RUN_KEYS_MAX {
                self.pull.reset_run();
            }
            unim_log!("CONTEXT", "vowel_pull {}: 단어 모드 다시 조합", why);
            return true;
        }

        let (nc, np) = self.pull_simulate(&new_keys);
        let new_full = format!("{nc}{np}");
        let committed_n = self.pull.run_committed.chars().count();
        let keep = common_prefix_chars(&shown, &new_full)
            .min(committed_n)
            .min(nc.chars().count());
        let retract = committed_n - keep;
        if retract > 0 && !self.pull.host.retract_allowed {
            unim_log!("CONTEXT", "vowel_pull {}: 확정 글자 {}개 교체 필요, 교체 통로 없음 → 건너뜀", why, retract);
            return false;
        }

        // 실제 조합기를 새 키열로 다시 채운다. 이 run 의 확정분은 위에서 계산한 차이만 낸다.
        let mut saved = std::mem::take(&mut self.committed);
        self.composer.clear_queues_synced();
        self.composer.clear_jamo();
        self.preedit.clear();
        for &(j, m) in &new_keys {
            self.compose_and_route(j, m);
        }
        // 엔진이 아직 가져가지 않은 확정 글자(같은 키 처리 중 쌓인 것)는 이 run 의 꼬리다.
        // 지울 글자는 먼저 그 안에서 떼고, 모자란 만큼만 앱에 이미 들어간 글자를 지운다.
        let mut from_app = retract;
        while from_app > 0 && saved.pop().is_some() {
            from_app -= 1;
        }
        self.committed = saved;
        self.committed.extend(nc.chars().skip(keep));
        debug_assert_eq!(self.preedit, np);
        self.pull.run_committed = nc;
        self.pull.run_keys = new_keys;
        if self.pull.run_keys.len() > RUN_KEYS_MAX {
            self.pull.reset_run();
        }
        self.pull.pending_retract += from_app;
        unim_log!("CONTEXT", "vowel_pull {}: 앞 확정 {}자 교체", why, retract);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hangul::jamo::{Cho, Jung};

    const CHO: &str = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ";
    const JUNG: &str = "ㅏㅐㅑㅒㅓㅔㅕㅖㅗㅘㅙㅚㅛㅜㅝㅞㅟㅠㅡㅢㅣ";

    /// 호환 자모 문자열 → 키열. `^` 다음 자모는 Shift 로 친 키.
    fn keys(s: &str) -> Vec<Key> {
        let mut out = Vec::new();
        let mut shifted = false;
        for c in s.chars() {
            if c == '^' {
                shifted = true;
                continue;
            }
            let meta = JamoMeta {
                origin: if shifted { JamoOrigin::Shifted } else { JamoOrigin::Plain },
                ..Default::default()
            };
            shifted = false;
            let j = if let Some(i) = CHO.chars().position(|x| x == c) {
                JamoEnum::Cho(Cho::from_sequence(i32::try_from(i).unwrap_or(i32::MAX)).unwrap())
            } else if let Some(i) = JUNG.chars().position(|x| x == c) {
                JamoEnum::Jung(Jung::from_sequence(i32::try_from(i).unwrap_or(i32::MAX)).unwrap())
            } else {
                panic!("자모 아님: {c}");
            };
            out.push((j, meta));
        }
        out
    }

    fn noshift_ctx(word: bool, retract: bool) -> HangulInputContext {
        let reg = crate::keystroke::profile::ProfileRegistry::builtin_only();
        let raw = crate::keystroke::profile::load_builtin_profile("ko_2bul_noshift").unwrap();
        let p = crate::keystroke::profile::resolve_inherits(&raw, &reg).unwrap();
        let mut c = HangulInputContext::new_with_profile(&p).unwrap();
        assert!(c.vowel_pull_enabled());
        c.set_accumulate_word(word);
        c.set_vowel_pull_retract_allowed(retract);
        c
    }

    /// 앱 화면 흉내: 엔진이 하듯 지울 개수만큼 지우고 확정분을 붙인다.
    struct Screen {
        ctx: HangulInputContext,
        app: String,
    }

    impl Screen {
        fn new(word: bool, retract: bool) -> Self {
            Self { ctx: noshift_ctx(word, retract), app: String::new() }
        }
        fn sync(&mut self) {
            for _ in 0..self.ctx.take_pull_retract() {
                self.app.pop();
            }
            self.app.push_str(self.ctx.get_committed());
            self.ctx.clear_committed();
        }
        fn typ(&mut self, s: &str) -> &mut Self {
            for (j, m) in keys(s) {
                self.ctx.process_jamo_with_meta(j, m);
                self.sync();
            }
            self
        }
        fn bs(&mut self) -> &mut Self {
            self.ctx.backspace();
            self.sync();
            self
        }
        fn shown(&self) -> String {
            format!("{}{}", self.app, self.ctx.get_preedit_display())
        }
    }

    /// 단어 모드와 (교체 통로가 있는) 음절 모드에서 같은 결과.
    fn both(input: &str, expect: &str) {
        for word in [true, false] {
            let mut s = Screen::new(word, true);
            s.typ(input);
            assert_eq!(s.shown(), expect, "input={input} word={word}");
        }
    }

    #[test]
    fn lone_double_initial_is_not_split() {
        // 받침이 아닌 X(ㄱㄱ=ㄲ 단독 초성) 는 쪼개지 않는다.
        both("ㄱㄱㄱㅏㅏ", "ㄲ가ㅏ");
        // 한 + ㄱㄱㄱ: ㄴ 에 붙지 못한 ㄱ 은 새 초성이 되어 ㄱㄱ=ㄲ, 남은 ㄱ 이 가. 앞의 ㄲ 도
        // 단독 초성이므로 이어지는 ㅏㅏ 는 끌어오지 않는다.
        both("ㅎㅏㄴㄱㄱㄱㅏㅏ", "한ㄲ가ㅏ");
    }

    #[test]
    fn shifted_vowel_repeat_is_not_pulled() {
        both("ㅎㅏㄱㄱ^ㅖ^ㅖ", "학계ㅖ");
        both("ㅎㅏㄱㄱ^ㅒ^ㅒ", "학걔ㅒ");
    }

    #[test]
    fn pull_after_double_final_and_in_a_row() {
        both("ㅂㅏㄱㄱㄱㅏㅏ", "박까");
        both("ㅎㅏㄱㄱㅛㅛㄱㄱㅏㅏ", "하꾜까");
    }

    #[test]
    fn syllable_mode_resyncs_after_backspace_on_moved_consonant() {
        // 학교 ⌫ → 학ㄱ. 모음이 붙으면 추적이 다시 맞는다.
        let mut s = Screen::new(false, true);
        s.typ("ㅎㅏㄱㄱㅛ").bs();
        assert_eq!(s.shown(), "학ㄱ");
        s.typ("ㅏㄱㄱㅏㅏ");
        assert_eq!(s.shown(), "학가까");
        // 학ㄱ 뒤 자음이 이어져 추적이 끝내 어긋나면 그 한 번은 건너뛰고, 다음 끌어오기는 된다.
        let mut s = Screen::new(false, true);
        s.typ("ㅎㅏㄱㄱㅛ").bs().typ("ㄱㅏㅏ");
        assert_eq!(s.shown(), "학까ㅏ");
        s.typ("ㅂㅏㄱㄱㅗㅗ");
        assert_eq!(s.shown(), "학까ㅏ바꼬");
    }

    #[test]
    fn undrained_commit_is_trimmed_before_app_text() {
        // 호출부가 키마다 확정분을 비우지 않아도(한 번에 여러 키 투입) 지울 글자는 먼저
        // 아직 내보내지 않은 확정분에서 뗀다 — 앱 글자를 지우거나 중복으로 넣지 않는다.
        let mut c = noshift_ctx(false, true);
        for (j, m) in keys("ㅎㅏㄱㄱㅛㅛ") {
            c.process_jamo_with_meta(j, m);
        }
        assert_eq!(c.take_pull_retract(), 0);
        assert_eq!(format!("{}{}", c.get_committed(), c.get_preedit_display()), "하꾜");
    }

    #[test]
    fn repeated_same_purpose_keeps_run() {
        let mut s = Screen::new(true, true);
        s.typ("ㅎㅏㄱㄱㅛ");
        s.ctx.set_vowel_pull_suspended(false);
        s.typ("ㅛ");
        assert_eq!(s.shown(), "하꾜");
    }

    #[test]
    fn default_state_keeps_stretch_cancel_on() {
        assert!(VowelPull::default().stretch_cancel);
        assert!(HangulInputContext::new(ComposerType::TwoBul).vowel_pull_stretch_cancel());
    }

    #[test]
    fn plain_double_consonant_rules_unchanged() {
        both("ㅎㅏㄱㄱㅛ", "학교");
        both("ㅂㅏㄱㄱ", "밖");
        both("ㅇㅣㅅㅅㅇㅓ", "있어");
        both("ㅂㅏㄷㄷㅏ", "받다");
        both("ㄱㄱㅗ", "꼬");
        both("ㄱㅕㅣ", "계");
        both("ㄱㅑㅣ", "걔");
    }

    #[test]
    fn repeated_vowel_pulls_the_consonant() {
        both("ㅎㅏㄱㄱㅛㅛ", "하꾜");
        both("ㅂㅏㄷㄷㅏㅏ", "바따");
        both("ㅇㅏㅂㅂㅏㅏ", "아빠");
        both("ㅇㅣㅅㅅㅓㅓ", "이써");
        both("ㄱㅏㅈㅈㅏㅏ", "가짜");
        // 끌어온 뒤 이어 치기
        both("ㅎㅏㄱㄱㅛㅛㄴ", "하꾠");
        both("ㅎㅏㄱㄱㅛㅛㄴㅏ", "하꾜나");
    }

    #[test]
    fn pulls_the_last_consonant_of_a_compound_final() {
        both("ㅎㅏㄴㅈㅈㅗㅗㄱ", "한쪽");
        both("ㅎㅏㄹㄱㄱㅏㅏ", "할까");
        both("ㅂㅓㄹㅅㅅㅓㅓ", "벌써");
        both("ㅇㅓㅂㅅㅅㅓㅓ", "업써");
    }

    #[test]
    fn compound_vowel_repeats_its_first_vowel() {
        // 이미 겹모음이 된 뒤의 같은 모음은 끌어오기 아님.
        both("ㅎㅏㄱㄱㅗㅏㅏ", "학과ㅏ");
        // 첫 모음 반복으로 끌어온 뒤 겹모음 조합.
        both("ㅎㅏㄱㄱㅗㅗㅏ", "하꽈");
        // ㅖ·ㅒ 는 ㅕ/ㅑ 반복만 인정.
        both("ㅎㅏㄱㄱㅕㅕㅣ", "하꼐");
        both("ㅎㅏㄱㄱㅕㅣㅣ", "학계ㅣ");
        both("ㅎㅏㄱㄱㅑㅑㅣ", "하꺠");
    }

    #[test]
    fn not_a_pull() {
        // 첫소리 자리에서 이미 쌍자음 — 반복 모음은 새 글자.
        both("ㄱㄱㅗㅗ", "꼬ㅗ");
        // 다른 자음 둘.
        both("ㅎㅏㄱㄷㅗㅗ", "학도ㅗ");
        // 대상 아닌 자음(ㄴ+ㄴ 은 쌍초성 규칙 없음).
        both("ㅇㅏㄴㄴㅏㅏ", "안나ㅏ");
        // 모음이 바뀌면 아님.
        both("ㅎㅏㄱㄱㅛㅗ", "학교ㅗ");
    }

    #[test]
    fn shift_double_consonant_is_never_pulled() {
        both("ㅂㅏ^ㄲㅏ", "바까");
        both("ㅂㅏ^ㄲㅏㅏ", "바까ㅏ");
        // Shift ㄲ 받침 뒤 홑 ㄱ — 연타 쌍이 아니다.
        both("ㅂㅏ^ㄲㄱㅏㅏ", "밖가ㅏ");
    }

    #[test]
    fn backspace_right_after_pull_restores() {
        for word in [true, false] {
            let mut s = Screen::new(word, true);
            s.typ("ㅎㅏㄱㄱㅛㅛ");
            assert_eq!(s.shown(), "하꾜");
            s.bs();
            assert_eq!(s.shown(), "학교", "word={word}");
            // 그다음 ⌫ 는 각 모드의 평소 지우기: 음절 모드는 조합기에서 자모 하나(학ㄱ),
            // 단어 모드는 키 재생이라 받침 ㄱㄱ 이 다시 합쳐진다(핚) — 끌어오기와 무관한 기존 동작.
            s.bs();
            assert_eq!(s.shown(), if word { "핚" } else { "학ㄱ" }, "word={word}");
            // 되돌린 뒤 다시 반복 모음 → 다시 끌어온다.
            s.typ("ㅛㅛ");
            assert_eq!(s.shown(), "하꾜", "word={word}");
        }
    }

    #[test]
    fn stretch_cancel_keeps_both_vowels() {
        both("ㅊㅜㄱㄱㅜㅜㅜ", "축구ㅜㅜ");
        both("ㅊㅜㄱㄱㅜㅜㅜㅜ", "축구ㅜㅜㅜ");
        for word in [true, false] {
            let mut s = Screen::new(word, true);
            s.ctx.set_vowel_pull_stretch_cancel(false);
            s.typ("ㅊㅜㄱㄱㅜㅜㅜ");
            assert_eq!(s.shown(), "추꾸ㅜ", "word={word}");
        }
    }

    /// 음절 모드에서 교체 통로가 없으면 확정된 앞 글자를 건드리지 않는다(평소 두벌식).
    #[test]
    fn syllable_mode_without_retract_does_not_pull() {
        let mut s = Screen::new(false, false);
        s.typ("ㅎㅏㄱㄱㅛㅛ");
        assert_eq!(s.shown(), "학교ㅛ");
        assert_eq!(s.ctx.take_pull_retract(), 0);
    }

    /// 음절 모드 교체: 지울 개수는 이번 run 에서 바뀐 확정 글자 수만큼.
    #[test]
    fn syllable_mode_retract_counts() {
        let mut s = Screen::new(false, true);
        s.typ("ㄱㅏㅎㅏㄱㄱㅛ");
        assert_eq!(s.app, "가학");
        s.typ("ㅛ");
        assert_eq!(s.app, "가하");
        assert_eq!(s.ctx.get_preedit(), "꾜");
        s.bs();
        assert_eq!(s.app, "가학");
        assert_eq!(s.ctx.get_preedit(), "교");
    }

    #[test]
    fn boundary_and_suspend_reset_the_run() {
        let mut s = Screen::new(false, true);
        s.typ("ㅎㅏㄱㄱㅛ");
        s.ctx.commit();
        s.sync();
        s.typ("ㅛ");
        assert_eq!(s.shown(), "학교ㅛ", "확정 뒤에는 앞 낱말을 끌어오지 않는다");

        let mut p = Screen::new(true, true);
        p.ctx.set_vowel_pull_suspended(true);
        p.typ("ㅎㅏㄱㄱㅛㅛ");
        assert_eq!(p.shown(), "학교ㅛ", "비밀번호 칸 등에서는 끌어오지 않는다");
    }

    #[test]
    fn standard_2bul_is_untouched() {
        let mut c = HangulInputContext::new(ComposerType::TwoBul);
        assert!(!c.vowel_pull_enabled());
        for (j, m) in keys("ㅎㅏㄱㄱㅛㅛ") {
            c.process_jamo_with_meta(j, m);
        }
        c.commit();
        assert_eq!(c.get_committed(), "학교ㅛ");
    }
}
