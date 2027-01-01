//! 입력 처리 결과 및 팝업 액션 타입.
//!
//! `PopupAction`(엔진 → 프런트엔드 알림)과 `InputResult`(키 처리 후 상태 변화)를
//! 정의한다. 외부에서는 `crate::input_engine::{PopupAction, InputResult}` 경로로
//! 동일하게 접근한다.

use crate::keycode::{KeyCode, ModifierState};

/// 자동 영문 전환 트리거 — 두 카테고리.
///
/// - `Functional`: 제어 키(Escape/Tab/F*/Arrow* …), Shift 명시된 문자 키,
///   그리고 Ctrl/Alt/Super 조합 키(`key:Ctrl+B` 등). `keycode == code`
///   + `ctrl/alt/super 정확 일치` + `shift 조건` 으로 비교한다.
/// - `Character`: 키맵을 거쳐 산출된 char 와 비교한다. 비-QWERTY 한국어
///   레이아웃(예: 세벌식390) 에서도 사용자가 의도한 문자(`'/'` 등) 가 어떤
///   keycode 로 매핑되든 정확히 잡아낸다. shift 조건은 별도로 비교하지 않으며,
///   사용자가 `'/'` 와 `'?'` 를 구분하려면 둘 다 등록해야 한다. Ctrl/Alt/Super
///   조합 중에는 매칭하지 않는다(문자 카테고리는 비조합 전용).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AutoEnglishTrigger {
    /// `KeyCode` 기반 매칭.
    /// - `shift = None`: shift 무관 매칭
    /// - `shift = Some(true)`: shift 필수
    /// - `shift = Some(false)`: shift 없을 때만
    ///
    /// `ctrl`/`alt`/`super_key` 는 **정확 일치**(평 bool)다 — 표기에 등장한
    /// modifier 는 필수, 등장하지 않은 것은 눌리지 않아야 매칭한다. 예를 들어
    /// `key:Ctrl+B` 는 `Ctrl+Alt+B` 에는 발동하지 않는다. 세 값이 모두 `false`
    /// 이면 legacy(`Escape`)·`key:`/`char:` 비조합 트리거로, 종전 의미와 바이트
    /// 동일하게 동작한다.
    ///
    /// `Option<bool>`(무관) 이 아니라 평 bool(정확 일치)을 채택한 근거: press
    /// flow 의 단축키 가드(`press_key` 의 `control||alt||super` 분기)가 조합 키를
    /// 매처(`match_auto_english_trigger`)보다 먼저 조기 return 한다. 따라서 legacy
    /// 트리거(`key:Escape`)는 원래 어떤 조합(`Ctrl+Escape` 등)에서도 절대 발동한
    /// 적이 없다. modifier 를 "무관" 으로 두면, 가드 경로에 매처를 새로 추가하는
    /// 순간 legacy 트리거가 `Ctrl+Escape` 에 갑자기 발동해 하위호환이 깨진다.
    /// 정확 일치(false 필수)면 legacy 는 조합에서 구조적으로 불일치하므로 종전의
    /// '불발' 이 비트 단위로 보존된다.
    Functional {
        code: KeyCode,
        shift: Option<bool>,
        /// Ctrl 필수 여부 (정확 일치 — false 면 Ctrl 이 눌리지 않아야 매칭).
        ctrl: bool,
        /// Alt 필수 여부 (정확 일치).
        alt: bool,
        /// Super 필수 여부 (정확 일치).
        super_key: bool,
    },
    /// 키맵 산출 char 매칭. shift 무관 — 산출된 글자가 `ch` 와 같으면 발동.
    /// Ctrl/Alt/Super 가 하나라도 눌린 조합에서는 매칭하지 않는다.
    Character(char),
}

/// `AutoTypeFix` 토글 단축키가 가리키는 대상 플래그.
///
/// `press_key` 가 ATF 핫키 매칭 시 엔진의 `pending_atf_toggle` 에 적재하고, 호스트
/// (Linux `engine_worker` / Windows `text_service`)가 `take_atf_toggle()` 로 드레인해
/// `config.engine.auto_typefix.{enabled,forward,reverse}` 를 반전·persist 한다.
/// `InputResult`(`repr(C)` + unim-capi ABI)에는 필드를 추가하지 않으며,
/// `popup_pending_action` 선례와 동일한 out-of-band 드레인 패턴으로 ABI 를 보존한다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtfToggleKind {
    /// `AutoTypeFix` 마스터 게이트(`enabled`) 토글.
    Enabled,
    /// 순방향(영→한) 교정(`forward`) 토글.
    Forward,
    /// 역방향(한→영) 교정(`reverse`) 토글.
    Reverse,
    /// 숫자패드 입력(`engine.keypad_enabled`) 토글. 교정은 아니지만 저장·알림이 같아 같은 길을 쓴다.
    Keypad,
}

/// ATF 토글 단축키 1건 — base 키코드 + 수정자 **정확-일치** 요구 사항.
///
/// `AutoEnglishTrigger::Functional` 의 정확-일치 규약을 그대로 따른다: 네 수정자는
/// 모두 평 `bool` 이며 "지정한 수정자는 눌려 있어야 하고, 지정하지 않은 수정자는
/// 눌리면 안 된다". 덕분에 종전의 `shortcut_combo` 배제 가드가 없어도 앱 단축키가
/// 구조적으로 보호된다 — 사용자가 `F10` 만 등록했다면 `Shift+F10`(컨텍스트 메뉴)는
/// `shift` 불일치로 매칭 실패해 그대로 앱에 통과한다.
///
/// 수정자 없는 표기(`F10`)는 네 필드가 전부 `false` 로 파싱되어, 모든 수정자가
/// 떼어져 있을 때만 매칭한다 — 종전 동작과 비트 단위로 동일하다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AtfHotkey {
    /// 매칭 대상 base 키코드 (수정자 키는 파싱 단계에서 배제된다).
    pub code: KeyCode,
    /// 눌려 있어야 하는 수정자(정확 일치). Caps Lock·Num Lock 은 비교하지 않는다.
    pub mods: ModifierState,
}

impl AtfHotkey {
    /// 수정자를 하나도 요구하지 않는 표기(`F10`)인지 — 즉 모든 수정자가 떼어져
    /// 있을 때만 매칭하는 핫키인지.
    ///
    /// 프런트엔드 소비 판정(`InputEngine::is_atf_hotkey`)이 사용한다: 수정자 상태가
    /// 엔진까지 도달하지 않는 Windows TSF/IMM32 에서는 조합 표기 핫키가 `press_key`
    /// 에서 결코 매칭될 수 없으므로, 그 base 키코드를 미리 소비해 버리면 원래 기능
    /// (예: 맨 `F9` 한자)만 죽는다.
    #[must_use]
    pub fn is_bare(&self) -> bool {
        let m = self.mods;
        !m.control && !m.alt && !m.super_key && !m.shift
    }

    /// 이 키·수정자가 핫키와 정확히 일치하는가.
    #[must_use]
    pub fn matches(&self, code: KeyCode, m: ModifierState) -> bool {
        self.code == code
            && self.mods.control == m.control
            && self.mods.alt == m.alt
            && self.mods.super_key == m.super_key
            && self.mods.shift == m.shift
    }
}

/// 팝업 페이지 이동 방향 (마우스 ◀/▶ 버튼 등에서 사용).
///
/// 한자/특수문자/이모지 팝업의 wrap-around 페이지 이동에 공통으로 쓰인다.
/// `Prev`는 이전 페이지(첫 페이지에서는 마지막으로 wrap), `Next`는 다음 페이지
/// (마지막 페이지에서는 첫 페이지로 wrap).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageDirection {
    /// 이전 페이지로 이동 (첫 페이지면 마지막으로 wrap).
    Prev,
    /// 다음 페이지로 이동 (마지막 페이지면 첫 페이지로 wrap).
    Next,
}

/// 팝업 동작 (`ProcessKeyEvent` 후 발생)
#[derive(Debug, Clone)]
pub enum PopupAction {
    /// 한자 팝업 표시
    ShowHanja {
        target: String,
        candidates: Vec<(String, String)>,
        /// 활성 영문 키맵의 상단 행 라벨 (expanded 9x9 컬럼 헤더용).
        top_row: String,
    },
    /// 특수문자 팝업 표시
    ShowSpecial {
        target: String,
        characters: Vec<String>,
        top_row: String,
    },
    /// 이모지 팝업 표시 (Super+. 단축키)
    ///
    /// PR #1 (emoji overhaul, OPTION X): payload 가 한자/특수문자처럼
    /// 카테고리·페이지·MRU 데이터를 함께 push 하도록 확장됐다.
    ///
    /// - `target_cat_id`: 시작 카테고리 id ("Recent" / "`SmileysPeople`" / ...).
    /// - `items`: 시작 카테고리의 1 페이지 (최대 81개) 슬라이스.
    /// - `top_row`: 활성 영문 키맵 상단 9 문자 (Letter 키 점프 + 컬럼 헤더).
    /// - `recent`: 'Recent' 탭에 표시할 MRU 이모지 (시작 시 캐시).
    /// - `categories`: 좌측 9 탭 메타 — `(id, ko, en, count)` 4-튜플.
    ///
    /// 옛 `ShowEmoji` (cursor only) 시그널은 PR #5 cleanup 까지 dual-emit 한다 —
    /// `unim-dbus/src/service.rs` 가 양쪽 시그널을 모두 발행 (backward compat).
    ShowEmoji {
        target_cat_id: String,
        items: Vec<String>,
        top_row: String,
        recent: Vec<String>,
        categories: Vec<(String, String, String, u32)>,
        /// 활성 영문 키맵 홈 행 9 문자 (이모지 카테고리 단축키 표시용).
        home_row: String,
    },
    /// 팝업 숨김
    HidePopup,
    /// 페이지/선택 변경 (UI 업데이트용)
    PopupNavigate {
        page: usize,
        total_pages: usize,
        selected: usize,
        rows: usize,
        cols: usize,
        sel_row: usize,
        sel_col: usize,
    },
    /// 한자 즐겨찾기 상태 변경 (UI 갱신용)
    HanjaBookmarkChanged {
        /// 전체 후보 인덱스 (0-based)
        index: usize,
        /// 새 즐겨찾기 상태 (true=등록됨)
        bookmarked: bool,
    },
    /// 한자 후보가 즐겨찾기 토글로 재정렬됨.
    ///
    /// frontend는 후보 리스트 + 즐겨찾기 플래그 + cursor 위치를 한 번에 교체해야 한다.
    /// `SelectHanja` 인덱스 미스매치를 피하려면 frontend가 이 액션을 받기 전엔
    /// 새 후보로 selection을 보내지 않아야 한다.
    HanjaCandidatesReordered {
        /// 변환 대상 음절 (그대로 유지)
        target: String,
        /// (한자, 뜻) 쌍 — 재정렬된 새 순서
        candidates: Vec<(String, String)>,
        /// candidates와 동일 순서의 즐겨찾기 플래그
        bookmarks: Vec<bool>,
        /// 토글된 한자의 새 전체 인덱스 (커서 점프 위치)
        new_cursor: usize,
        /// 새 페이지 (0-based)
        page: usize,
        /// 새 `sel_row`
        sel_row: usize,
        /// 새 `sel_col`
        sel_col: usize,
        /// 토글된 한자의 새 즐겨찾기 상태 (편의용).
        /// `was_bookmarked`와 항상 반대 (toggle).
        bookmarked: bool,
        /// 토글 직전의 즐겨찾기 상태.
        ///
        /// frontend가 ON→OFF 전환을 감지해 "원위치 점프 flash" 시각 신호를 띄우는 용도.
        /// `was_bookmarked == true && bookmarked == false` 이면 사용자가 별을 해제한 케이스.
        was_bookmarked: bool,
    },
    /// 마우스 ◀/▶ 버튼 등 외부 RPC로 페이지가 이동했음을 알리는 액션.
    ///
    /// 기존 `PopupNavigate`로 prefix-가능하지만, frontend가 "사용자가 명시적으로
    /// 페이지를 바꿨다"는 시각 단서(짧은 transition 등)를 띄울 수 있도록 별도 액션으로 분리.
    /// payload는 새 페이지 인덱스 단일 값 — 페이지 외 상태(cursor 등)는
    /// 동시에 함께 발행되는 `PopupNavigate`가 전달한다.
    PageJump {
        /// 이동 후 페이지 인덱스 (0-based).
        page_index: u32,
    },
}

/// 한자 단어 교체 페이로드 (`HANJA_WORD_SPEC` §2.6·§4.1).
///
/// 대상①(`HanjaSource::RecentWord`) 확정에서 이미 앱에 확정된 접두를 지우고 한자를
/// 넣어야 할 때, 그리고 대상③(`HanjaSource::SurroundingWord`) 확정에서만 엔진이 남긴다.
/// `InputResult`(`repr(C)` ABI)를 건드리지 않는 out-of-band 채널이며(`pending_atf_toggle`
/// 선례), 호스트가 `InputEngine::take_hanja_replacement()` 로 드레인해 `source` 에 맞는
/// 교체 채널로 내보낸다 — 대상① 은 `AutoTypefixApply(delete_chars, text, "")`, 대상③ 은
/// `ReplaceSurroundingText(delete_chars, delete_after_chars, text, expect_text)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HanjaReplacement {
    /// 앱에서 지울 글자 수. 대상① 은 확정 접두(완성 음절 — UTF-8 3바이트 확정),
    /// 대상③ 은 커서 **앞** a자.
    pub delete_chars: u32,
    /// 대상③ 만: 커서 **뒤** b자. 그 외 0.
    pub delete_after_chars: u32,
    /// 팝업 진입 당시 preedit 글자 수. 조합 텍스트가 문서 안에 있는 호스트(TSF)가
    /// 교체 범위를 `delete_chars + preedit_chars` 로 잡을 때 쓴다. 대상③ 은 0.
    pub preedit_chars: u32,
    /// 넣을 텍스트 (출력 형식 적용 완료).
    pub text: String,
    /// 확정 대상의 출처 — 교체 채널 선택 기준(`SurroundingWord` → `ReplaceSurroundingText`).
    pub source: HanjaSource,
    /// 대상③ 만: 지울 한글 원문(= target). 프런트가 문서와 대조한다. 그 외 "".
    pub expect_text: String,
}

/// 한자 변환 대상의 출처 (`HANJA_WORD_SPEC` §1.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HanjaSource {
    /// preedit 마지막 음절 (종전 동작).
    #[default]
    Syllable,
    /// 대상① 음절 확정 모드 — 최근 확정 음절 버퍼 + preedit 의 최장 사전 접미.
    RecentWord,
    /// 대상① 단어 확정 모드 / preedit 내부 일치 — 접미 앞 preedit 은 커밋 접두로 보존.
    WordBuffer,
    /// 대상② 앱 선택 영역.
    Selection,
    /// 대상③ 커서 주변 단어 — 확정된 한글을 커서 기준 앞 a자·뒤 b자로 교체(§2.4b).
    SurroundingWord,
}

/// 클라이언트 능력 비트 — `SetClientCapabilities`(`DBus`) / `set_surrounding_word_caps`.
/// 대상③ 허용 조건은 `REPLACE && (SELECTION_RELIABLE || POINTER_HINTS)`.
pub const SURROUNDING_CAP_REPLACE: u32 = 0x1;
pub const SURROUNDING_CAP_SELECTION_RELIABLE: u32 = 0x2;
pub const SURROUNDING_CAP_POINTER_HINTS: u32 = 0x4;

/// `SurroundingHint` kind — 프런트가 엔진 밖에서 관측한 사건.
pub const SURROUNDING_HINT_KEY: u32 = 1;
pub const SURROUNDING_HINT_POINTER_PLAIN: u32 = 2;
pub const SURROUNDING_HINT_POINTER_SELECT: u32 = 3;
pub const SURROUNDING_HINT_PRIMARY_CHANGED: u32 = 4;
pub const SURROUNDING_HINT_SELECTION_UNKNOWN: u32 = 5;
/// 입력란(필드) 포커스 — 창 `FocusIn` 이 오지 않는 push 프런트(GNOME)가 필드가 바뀔 때 보낸다.
/// push 컨텍스트에서만 효력이 있다(FocusIn 과 같은 표시, 단 모드 복원·ATF 리셋은 없음).
pub const SURROUNDING_HINT_FIELD_FOCUS: u32 = 6;
/// PRIMARY 선택이 비어 있음 — push 프런트(GNOME)가 한자키 직전에 보낸다. 원인이 `PRIMARY_CHANGED` 단독인
/// 선택 가능 표시만 풀어, 클릭으로 선택이 해제된 뒤의 한자키가 선택 거부(selpossible)로 막히지 않게 한다.
/// push 컨텍스트에서만 효력이 있다.
pub const SURROUNDING_HINT_PRIMARY_EMPTY: u32 = 7;
/// 앱 표면 눌림 — push 프런트(GNOME)가 IM reset 시점에 본 눌림. 눌린 곳이 글 영역인지는 모른다(스크롤바·헤더바일 수
/// 있음). 낡음 표시·보류 취소를 하고 포커스 원인(FocusIn·FieldFocus)의 선택 가능 표시만 푼다. push 컨텍스트에서만 효력이 있다.
pub const SURROUNDING_HINT_POINTER_APP: u32 = 8;

/// R6 — 키 없는 커서 이동 뒤 이 시간(ms)이 지나야 FocusIn·FieldFocus 원인 플래그를 푼다.
pub const SURROUNDING_SETTLE_MS: u64 = 300;
/// R7 — 낡음 거절을 이 시간(ms)만큼 미뤄 다음 보고를 기다린다.
pub const SURROUNDING_DEFER_WAIT_MS: u64 = 150;
/// 한자키 시점부터 판정 보류의 총 대기 상한(ms) = SETTLE + WAIT. 보고가 더 와도 이 시각을 넘기지 않는다.
pub const SURROUNDING_DEFER_TOTAL_MAX_MS: u64 = SURROUNDING_SETTLE_MS + SURROUNDING_DEFER_WAIT_MS;

/// 앱의 커서 주변 글 보고 이력([`SurroundingWordCarry`] 의 일부).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ReportCarry {
    /// 마지막 보고가 글을 담았는가(push 컨텍스트).
    pub(super) had_report: bool,
    /// 포커스 뒤 글을 담은 보고가 한 번이라도 왔는가(상용구 경계 판정).
    pub(super) app_reported: bool,
}

/// 대상③ 신선도·선택 거부 상태 — 엔진 재생성(Reset·FocusOut)을 건너 이월하는 묶음.
/// 필드는 크레이트 내부 전용이며 호출부는 `surrounding_word_carry` / `restore_*` 로만 옮긴다.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SurroundingWordCarry {
    pub(super) caps: u32,
    /// 프런트 종류 꼬리표(로그 전용). `Default` 는 빈 문자열이라 복원 시 "" 이면 건너뛴다.
    pub(super) client_tag: &'static str,
    pub(super) stale: bool,
    /// 선택 가능 표시와 그 원인.
    pub(super) selection: SelectionCarry,
    /// push 전용 — 마지막 surrounding 보고가 비어 있지 않은 문맥이었는가(1비트). 포커스 때 false.
    /// 앱이 커서 주변 글을 알려 온 이력.
    pub(super) reports: ReportCarry,
    pub(super) exhausted: bool,
    /// push 전용 — 마지막 "키 없는 커서 이동" 후보 시각(ms). 포커스 때 비워진다.
    pub(super) move_at: Option<u64>,
    /// push 전용 — 마지막 select 신호(`PRIMARY_CHANGED`·`POINTER_SELECT`) 시각(ms).
    pub(super) last_select_ms: Option<u64>,
    /// push 전용 — 마지막 포커스 표시(FocusIn·`FIELD_FOCUS`) 시각(ms). 포커스 직후 SETTLE 안에 앱이 스스로 옮긴
    /// 커서를 클릭 후보로 세지 않는 기준(R5) — 엔진이 재생성돼도 보호가 끊기지 않게 이월한다.
    pub(super) focus_at: Option<u64>,
    /// 호스트가 마지막으로 넘긴 단조 ms.
    pub(super) now_ms: u64,
}

/// [`SurroundingWordCarry`] 안의 선택 가능 표시 묶음.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SelectionCarry {
    pub(super) possible: bool,
    pub(super) flag_cause: u8,
    /// push 전용 — 선택 가능 표시를 세운 원인 비트의 누적(`SelFlagCause::bit`). 표시를 풀 때 0.
    pub(super) cause_bits: u8,
}

/// 사전 최장 키 길이(글자) — 대상 탐색·선택 판정 상한.
pub const HANJA_MAX_KEY_CHARS: usize = 18;
/// 최근 확정 음절 버퍼 상한(글자) — 사전 최장 키 − preedit 1자.
pub const RECENT_SYLLABLE_CAP: usize = 17;

/// 입력 처리 결과
///
/// 키 입력 처리 후의 상태 변화를 나타냅니다.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct InputResult {
    /// 키 입력이 소비되었는지 여부
    /// true면 애플리케이션으로 전달하지 않음
    pub consumed: bool,
    /// preedit 문자열이 변경되었는지 여부
    pub preedit_changed: bool,
    /// commit 문자열이 변경되었는지 여부  
    pub commit_changed: bool,
    /// 한자 후보가 사용 가능한지 여부
    pub hanja_candidates_available: bool,
    /// 특수문자 후보가 사용 가능한지 여부
    pub special_char_candidates_available: bool,
}

impl InputResult {
    /// 키가 소비되지 않은 결과
    #[must_use]
    pub fn not_consumed() -> Self {
        Self {
            consumed: false,
            preedit_changed: false,
            commit_changed: false,
            hanja_candidates_available: false,
            special_char_candidates_available: false,
        }
    }

    /// 키가 소비된 결과
    #[must_use]
    pub fn consumed() -> Self {
        Self {
            consumed: true,
            preedit_changed: false,
            commit_changed: false,
            hanja_candidates_available: false,
            special_char_candidates_available: false,
        }
    }

    /// preedit 변경된 결과
    #[must_use]
    pub fn preedit_updated() -> Self {
        Self {
            consumed: true,
            preedit_changed: true,
            commit_changed: false,
            hanja_candidates_available: false,
            special_char_candidates_available: false,
        }
    }

    /// commit 발생한 결과
    #[must_use]
    pub fn committed() -> Self {
        Self {
            consumed: true,
            preedit_changed: true,
            commit_changed: true,
            hanja_candidates_available: false,
            special_char_candidates_available: false,
        }
    }

    /// commit 발생 후 키 통과 (Enter, Tab 등 특수키용)
    /// commit은 발생하지만 키는 애플리케이션으로 전달됨
    #[must_use]
    pub fn committed_passthrough() -> Self {
        Self {
            consumed: false,
            preedit_changed: true,
            commit_changed: true,
            hanja_candidates_available: false,
            special_char_candidates_available: false,
        }
    }

    /// 한자 후보 사용 가능 (preedit 유지 — 팝업 중 조합 문자 표시)
    #[must_use]
    pub fn hanja_candidates() -> Self {
        Self {
            consumed: true,
            preedit_changed: true,
            commit_changed: false,
            hanja_candidates_available: true,
            special_char_candidates_available: false,
        }
    }

    /// 특수문자 후보 사용 가능 (preedit 유지 — 팝업 중 조합 문자 표시)
    #[must_use]
    pub fn special_char_candidates() -> Self {
        Self {
            consumed: true,
            preedit_changed: true,
            commit_changed: false,
            hanja_candidates_available: false,
            special_char_candidates_available: true,
        }
    }
}
