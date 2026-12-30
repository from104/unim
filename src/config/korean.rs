//! 한글 엔진 설정

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use super::layout::{KOREAN_LAYOUT_DUBEOLSIK, KoreanLayout, normalize_korean_layout_name};
use super::mode::{CommitUnit, HanjaOutputFormat, KeypadArrangement, UnpackLoneDouble};

fn default_true() -> bool {
    true
}

/// `word_mode_apps` 기본값 — Smart 확정 단위 게이트가 이 목록의 프로세스 실행 파일명
/// (정확일치)만 단어 모드로 켠다. 플랫폼 분기: Windows 는 `winword.exe`(MS Word)만
/// seed, 그 외(리눅스 등)는 빈 목록이다.
///
/// `winword.exe` 는 리눅스에서 실행될 수 없어 seed 해봐야 죽은 항목이고, Smart 게이트가
/// 매 앱마다 무의미하게 비교하게 만든다. 따라서 리눅스 기본값은 빈 목록으로 두고,
/// 필요한 사용자만 config `word_mode_apps` 로 명시 추가한다(빈 목록이어도 Smart 는
/// Syllable 과 동일 동작). wmux(xterm.js/Blink)는 양 플랫폼 모두 제외됨: 역방향 자동교정이
/// 음절모드에서 synth 라우팅(`sink_asymmetric`, `OnTestKeyDown` 미발화 감지)으로 동작
/// 확인돼(device-QA PASS) 더는 단어 모드가 필요 없다.
fn default_word_mode_apps() -> Vec<String> {
    #[cfg(target_os = "windows")]
    {
        vec!["winword.exe".to_string()]
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

/// 끌어오기(vowel pull) 사용자 선호.
///
/// 끌어오기를 지원하는 자판(`supports_vowel_pull`, 예: `ko_2bul_noshift`)에서만 의미가 있다.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VowelPullConfig {
    /// 끌어온 직후 같은 모음을 또 치면 끌어오기를 취소하고 모음 둘을 살린다(늘여쓰기).
    /// 기본 `true`.
    pub stretch_cancel: bool,
    /// [DEPRECATED] 구 위치의 홀로 쌍자음 풀어쓰기 스위치. 읽기 전용이다(직렬화하지 않음).
    /// 로드 때 `true` 면 `engine.korean.unpack_lone_double` 키가 **없을 때만** `on` 으로
    /// 옮기고 이 값은 버린다. `false` 는 옮기지 않는다(전체 설정을 저장하는 앱이 기본값 `false`
    /// 를 박아 두었을 수 있어, `off` 로 옮기면 자판 명세가 막힌다).
    #[serde(default, skip_serializing)]
    pub unpack_lone_on_space: bool,
}

impl Default for VowelPullConfig {
    fn default() -> Self {
        Self {
            stretch_cancel: true,
            unpack_lone_on_space: false,
        }
    }
}

/// 한국어 엔진 설정
///
/// Phase 8에서 `layout` 필드가 enum에서 문자열로 통합됨. 이전의 `custom_layout`
/// 우회 필드는 제거되었고, 레거시 YAML(`layout: Dubeolsik` / `custom_layout: X`)은
/// `Deserialize` 구현에서 자동 흡수된다.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, from = "KoreanConfigCompat")]
pub struct KoreanConfig {
    /// 한국어 자판 프로필 이름(레지스트리 키). 기본값 `ko_2bulstd`.
    pub layout: KoreanLayout,
    /// 활성 규칙 세트 이름 목록 (자판 프로필 v1 — `docs/archive/plans/LAYOUT_PROFILE_V1.md` §3.5).
    ///
    /// engine 측 `LayoutProfile.active_rule_sets`(Option<Vec<String>>) 의미와 일치:
    /// - `None` = 미설정. 프로필 기본값 사용(각 `rule_sets.<name>.active` 그대로).
    /// - `Some(list)` = 명시적 활성 목록. 목록에 있는 이름만 active, 나머지 강제 off.
    /// - `Some(vec![])` = 사용자가 모든 규칙 세트를 끔(All OFF). 프로필 기본값으로
    ///   되돌리지 **않으며** 이 의도가 그대로 유지된다.
    ///
    /// `None`은 `serde(skip_serializing_if = "Option::is_none")`로 YAML에서 필드 자체가
    /// 누락된다(기본 상태에서 config.json이 깔끔). `Some(vec![])`은 `[]`로 명시 저장.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_rule_sets: Option<Vec<String>>,

    /// 키맵(자판 프로필)별 `active_rule_sets` 스냅샷 캐시 — 사용자 편의용.
    ///
    /// GTK 설정에서 자판을 전환할 때 이전 자판의 활성 룰셋 ON/OFF 상태를 잃지 않도록
    /// 키맵 이름을 키로 매핑해 보존한다. 기본값은 빈 맵 (캐시 미사용 → 프로필 기본값).
    ///
    /// - **Key**: `effective_layout_name()` (정규화된 자판 이름, 예: `ko_2bulstd`).
    /// - **Value**: 그 자판에서 사용자가 마지막으로 설정한 active `rule_sets` 이름 목록.
    ///   빈 vec(`[]`)도 유효한 의도("모두 OFF") — `active_rule_sets: Some(vec![])` 의미와 동일.
    ///
    /// daemon은 본 캐시를 읽지 **않는다** — 활성 자판의 효과는 `active_rule_sets` 만 결정.
    /// GUI가 자판 전환 시 본 캐시에서 새 자판의 값을 꺼내 `active_rule_sets`로 복원한다.
    ///
    /// `BTreeMap`은 직렬화 순서 안정성 (자판명 알파벳 순서). 빈 맵일 때 YAML에서 누락.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub layout_rule_sets: BTreeMap<String, Vec<String>>,

    /// 모아치기 — 양방향 자모 결합 사용자 재정의.
    ///
    /// `None` = 자판 프로필 기본값 사용(`supports_moachigi=true` 자판의 `bidirectional_combine`).
    /// `Some(true/false)` = 사용자가 프로필 기본값을 재정의.
    /// `supports_moachigi=false` 자판에서는 무시된다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bidirectional_combine: Option<bool>,

    /// 모아치기 — 동시 입력 시간 (밀리초).
    ///
    /// `None` = OPT-IN OFF (미설정). GUI/CLI 활성화 토글 시 60ms 기본값으로 채운다.
    /// `Some(0)` = 동시 입력 OFF. `Some(N)` = N ms 이내에 들어온 키를 한 음절로 모아 처리.
    /// 유효 범위: 10-200ms (0=OFF, 1-9·201+ 은 거부). 권장 기본값 60ms.
    /// `supports_moachigi=false` 자판에서는 무시된다.
    /// `bidirectional_combine`과 독립적으로 동작 (Phase 5a~: 두 옵션 분리).
    /// `InputEngine` 레벨 `ChordBuffer`로 구현됨 (idle flush + `force_flush` 패턴).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chord_window_ms: Option<u16>,

    /// 조합 확정 단위 — 음절/단어/스마트 (기본 `Smart`).
    ///
    /// `Word` 면 엔진이 `accumulate_word` 를 켜 단어 경계까지 preedit 을 누적한다
    /// (자동교정 substrate). 레거시 `word_commit: true` config 는 `KoreanConfigCompat`
    /// 브리지에서 `commit_unit` 미지정 시 `Word` 로, 그 외 미지정은 기본값(`Smart`)으로
    /// 승격된다. TSF 게이트가 이 값을 앱별 단어모드 desired 판정에 사용한다.
    #[serde(default)]
    pub commit_unit: CommitUnit,

    /// 한자 출력 형식 — 한자 팝업 확정 문자열의 서식 (기본 `Hanja`, 한자만).
    ///
    /// 단음절 변환과 한자 단어 변환에 공통 적용된다. 구 config.json 에는 필드가
    /// 없으므로 `KoreanConfigCompat` 브리지를 거쳐 기본값 `Hanja`(종전 동작)로
    /// 채워진다.
    #[serde(default)]
    pub hanja_output_format: HanjaOutputFormat,

    /// 단어 모드(단어 단위 조합) 대상 앱 목록 — 프로세스 실행 파일명 정확일치.
    ///
    /// `Smart` 확정 단위 게이트가 이 목록에 정확히 일치하는 포그라운드 앱만 단어 모드로
    /// 켠다(그 외는 음절 단위). Windows TSF 는 프로세스 실행 파일명, Linux `unim-daemon`
    /// 은 `desired_word_mode` 게이트가 `app_id`(대소문자 무시)로 비교하며 터미널·XIM 은 제외.
    /// 기본값 `["winword.exe"]`. wmux 는 역방향 음절모드 synth 라우팅 동작 확인 후 제외됨.
    /// 앱 호환을 코드 릴리스와 분리(config.json/CLI 로 편집, `maybe_reload_config` 핫리로드).
    #[serde(default = "default_word_mode_apps")]
    pub word_mode_apps: Vec<String>,

    /// 끌어오기(vowel pull) 사용자 선호. 키가 없으면 기본값.
    #[serde(default)]
    pub vowel_pull: VowelPullConfig,

    /// 홀로 쌍자음 풀어쓰기 — `layout`(자판 명세를 따름, 기본)·`on`·`off`.
    /// 끌어오기와 무관하게 활성 조합에 `X+X=쌍초성` 이 있는 모든 한글 자판에서 의미가 있다.
    #[serde(default)]
    pub unpack_lone_double: UnpackLoneDouble,
    /// 숫자패드로 쓰는 키패드 자판 이름(`ko_pad_cheonjiin` 등). 비어 있으면 끔(기본).
    /// 본 자판(`layout`)과 따로 고르며 함께 쓸 수 있다.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub keypad_layout: String,
    /// 키패드 자판을 숫자패드에 놓는 방법. 기본은 자리를 맞춘다(숫자패드 맨 윗줄 = 휴대폰 맨 윗줄).
    #[serde(default)]
    pub keypad_arrangement: KeypadArrangement,
    /// 이만큼(밀리초) 쉬었다 누르면 같은 글쇠라도 새 글자로 본다. 0 = 끔(기본), 그 밖에는 500~3000.
    #[serde(default)]
    pub keypad_repeat_timeout_ms: u16,
    /// 숫자패드로 한글을 칠 때 배열을 작은 창으로 보여 준다(기본 켬). 키패드 자판을 고르지 않았으면 뜻이 없다.
    #[serde(default = "default_true")]
    pub keypad_popup: bool,
    /// 그 창이 비치지 않는 정도(50~100%, 기본 70). 글자는 늘 또렷하다.
    #[serde(default = "default_popup_opacity")]
    pub keypad_popup_opacity: u8,
}

fn default_popup_opacity() -> u8 {
    70
}

impl Default for KoreanConfig {
    fn default() -> Self {
        Self {
            layout: KOREAN_LAYOUT_DUBEOLSIK.to_string(),
            active_rule_sets: None,
            layout_rule_sets: BTreeMap::new(),
            bidirectional_combine: None,
            chord_window_ms: None,
            commit_unit: CommitUnit::default(),
            hanja_output_format: HanjaOutputFormat::default(),
            word_mode_apps: default_word_mode_apps(),
            vowel_pull: VowelPullConfig::default(),
            unpack_lone_double: UnpackLoneDouble::default(),
            keypad_layout: String::new(),
            keypad_arrangement: KeypadArrangement::default(),
            keypad_repeat_timeout_ms: 0,
            keypad_popup: true,
            keypad_popup_opacity: default_popup_opacity(),
        }
    }
}

impl KoreanConfig {
    /// 실제 로드할 프로필 이름을 반환. 단순히 `layout`의 clone이며 정식 이름으로
    /// 정규화(`normalize_korean_layout_name`)를 거친다. 레지스트리의 별칭 처리도
    /// 있어 두 단계 모두 안전하다.
    #[must_use]
    pub fn effective_layout_name(&self) -> String {
        normalize_korean_layout_name(&self.layout)
    }

    /// `keypad_repeat_timeout_ms` 로 쓸 수 있는 값인가: 0(끔) 또는 500~3000.
    #[must_use]
    pub fn is_valid_keypad_timeout(ms: u16) -> bool {
        ms == 0 || (500..=3000).contains(&ms)
    }

    /// `chord_window_ms` 값의 유효성 검증.
    ///
    /// - `None` = OK (미설정, OPT-IN OFF)
    /// - `Some(0)` = OK (명시적 OFF)
    /// - `Some(10..=200)` = OK (유효 범위)
    /// - `Some(1..=9)` = Err (너무 작음 — 입력 지연 유발)
    /// - `Some(201..)` = Err (너무 큼)
    ///
    /// # Errors
    ///
    /// 실패하면 까닭을 적은 문자열을 돌려준다.
    pub fn validate_chord_window_ms(value: Option<u16>) -> Result<(), String> {
        match value {
            None | Some(0) => Ok(()),
            Some(n) if (10..=200).contains(&n) => Ok(()),
            Some(n) if n < 10 => Err(format!(
                "chord_window_ms {n}은 범위를 벗어납니다. 유효값: 0(OFF) 또는 10-200ms"
            )),
            Some(n) => Err(format!(
                "chord_window_ms {n}은 범위를 벗어납니다. 유효값: 0(OFF) 또는 10-200ms"
            )),
        }
    }

    /// 한국어 자판 전환을 캐시 보존/복원과 함께 수행한다.
    ///
    /// **이 함수는 GUI 토글이 만드는 사용자 의도를 자판 전환 직후에도 유지하는
    /// 데에 핵심**이다 — 이전 자판의 `active_rule_sets`(Some)을 캐시에 저장하고,
    /// 새 자판의 캐시된 값(있으면)을 복원한다.
    ///
    /// - **이전 자판**: `active_rule_sets == Some(...)`이면 그 자판 이름으로
    ///   `layout_rule_sets`에 보존. `None` (프로필 기본값)은 캐시하지 않는다 —
    ///   "기본값 사용" 의도가 의미상 캐시 hit과 구별되어야 하기 때문.
    /// - **새 자판**: `layout_rule_sets[new_layout]`이 존재하면 그 값으로
    ///   `active_rule_sets` 복원, 없으면 `None`(프로필 기본값).
    ///
    /// 호출자가 새 프로필의 유효한 `rule_set` 이름 슬라이스를 알고 있으면
    /// `valid_rule_set_names`에 넘기면 stale 이름을 자동 정리한다 (예: 사용자가
    /// 캐시 후 프로필 JSON을 편집해 일부 `rule_set`을 제거한 경우). `None`이면 필터링
    /// 생략 — 다음 GUI/CLI 조작 때 정리된다.
    ///
    /// 같은 자판으로의 "전환"은 의미가 없으므로 무시한다 (캐시 변동 없음).
    pub fn switch_layout(&mut self, new_layout: &str, valid_rule_set_names: Option<&[String]>) {
        let new_norm = normalize_korean_layout_name(new_layout);
        let old_norm = self.effective_layout_name();
        if old_norm == new_norm {
            return;
        }

        // 1. 이전 자판의 명시 상태(Some) 보존. None은 캐시하지 않음.
        if let Some(active) = self.active_rule_sets.as_ref() {
            self.layout_rule_sets.insert(old_norm, active.clone());
        }

        // 2. 자판 변경.
        self.layout.clone_from(&new_norm);

        // 3. 새 자판의 캐시 복원 (없으면 None → 프로필 기본값 사용).
        self.active_rule_sets = self.layout_rule_sets.get(&new_norm).cloned();

        // 4. stale rule_set 이름 정리 (호출자가 valid 집합 제공한 경우).
        if let (Some(list), Some(valid)) = (self.active_rule_sets.as_mut(), valid_rule_set_names) {
            list.retain(|n| valid.iter().any(|v| v == n));
        }
    }

    /// 현재 자판의 `active_rule_sets` 값을 캐시(`layout_rule_sets`)에 동기화한다.
    /// 사용자 토글 또는 CLI `set` 직후에 호출.
    ///
    /// - `Some(list)` → `layout_rule_sets[current_layout] = list` (덮어쓰기).
    /// - `None` (프로필 기본값으로 재설정 의도) → 해당 자판의 캐시 entry 제거.
    ///   (캐시가 남아있으면 다음 자판 전환 시 stale Some으로 복원되어 사용자 의도와
    ///   어긋난다.)
    pub fn cache_active_rule_sets(&mut self) {
        let layout = self.effective_layout_name();
        match self.active_rule_sets.as_ref() {
            Some(list) => {
                self.layout_rule_sets.insert(layout, list.clone());
            }
            None => {
                self.layout_rule_sets.remove(&layout);
            }
        }
    }
}

/// 역직렬화 호환 레이어.
///
/// 아래 3가지 형태를 모두 `KoreanConfig`로 승격한다:
/// - 현재 포맷 (`layout: "ko_2bulstd"`, `active_rule_sets: [...]`)
/// - 레거시 Phase 4b (`layout: "Dubeolsik"`, `custom_layout: "X"`)
/// - 레거시 Phase 4a (`layout: "Dubeolsik"`)
/// - 레거시 pre-Phase 4 (`layout: Dubeolsik` as bare YAML — serde yaml도 String으로 읽음)
#[derive(Deserialize)]
#[serde(default)]
struct KoreanConfigCompat {
    pub(super) layout: String,
    pub(super) preedit_johab: bool,
    pub(super) word_commit: bool,
    /// `serde(default)` + `Option<Vec<String>>` — YAML에 키 자체가 없으면 `None`,
    /// 있으면 `Some(...)` (빈 list `[]` 포함, 이는 "모두 OFF" 의도).
    #[serde(default)]
    pub(super) active_rule_sets: Option<Vec<String>>,
    /// 키맵별 `active_rule_sets` 캐시 (GTK GUI 사용자 편의용).
    #[serde(default)]
    pub(super) layout_rule_sets: BTreeMap<String, Vec<String>>,
    /// 레거시 override 필드 — Some이면 `layout`을 덮어씀. 본 통합 이후 제거됨.
    #[serde(default)]
    pub(super) custom_layout: Option<String>,
    /// 모아치기 — 양방향 자모 결합 사용자 재정의.
    #[serde(default)]
    pub(super) bidirectional_combine: Option<bool>,
    /// 모아치기 — 동시 입력 시간 (ms). 0=OFF. N ms 이내 키를 한 음절로 묶음 처리.
    #[serde(default)]
    pub(super) chord_window_ms: Option<u16>,
    /// 조합 확정 단위. `None` = 미지정(레거시 `word_commit` 브리지 대상).
    /// `Some(_)` = 명시 설정(브리지보다 우선).
    #[serde(default)]
    pub(super) commit_unit: Option<CommitUnit>,
    /// 한자 출력 형식. 구 config.json 에는 필드 자체가 없으므로 `#[serde(default)]`
    /// 로 `Hanja`(종전 동작)를 채운다.
    #[serde(default)]
    pub(super) hanja_output_format: HanjaOutputFormat,
    /// 단어 모드 앱 목록 (정확일치). 미지정 → 기본값(winword.exe).
    #[serde(default = "default_word_mode_apps")]
    pub(super) word_mode_apps: Vec<String>,
    /// 끌어오기 사용자 선호. 미지정 → 기본값(`stretch_cancel`=true).
    #[serde(default)]
    pub(super) vowel_pull: VowelPullConfig,
    /// 홀로 쌍자음 풀어쓰기. 미지정 → `layout`. `Option` 인 것은 "키 없음"과 `layout` 명시를
    /// 구분해, 키가 없을 때만 구 키(`vowel_pull.unpack_lone_on_space`)를 이관하기 위해서다.
    #[serde(default)]
    pub(super) unpack_lone_double: Option<UnpackLoneDouble>,
    #[serde(default)]
    pub(super) keypad_layout: String,
    #[serde(default)]
    pub(super) keypad_arrangement: KeypadArrangement,
    #[serde(default)]
    pub(super) keypad_repeat_timeout_ms: u16,
    #[serde(default = "default_true")]
    pub(super) keypad_popup: bool,
    #[serde(default = "default_popup_opacity")]
    pub(super) keypad_popup_opacity: u8,
}

impl Default for KoreanConfigCompat {
    fn default() -> Self {
        Self {
            layout: KOREAN_LAYOUT_DUBEOLSIK.to_string(),
            preedit_johab: false,
            word_commit: false,
            active_rule_sets: None,
            layout_rule_sets: BTreeMap::new(),
            custom_layout: None,
            bidirectional_combine: None,
            chord_window_ms: None,
            commit_unit: None,
            hanja_output_format: HanjaOutputFormat::default(),
            word_mode_apps: default_word_mode_apps(),
            vowel_pull: VowelPullConfig::default(),
            unpack_lone_double: None,
            keypad_layout: String::new(),
            keypad_arrangement: KeypadArrangement::default(),
            keypad_repeat_timeout_ms: 0,
            keypad_popup: true,
            keypad_popup_opacity: default_popup_opacity(),
        }
    }
}

impl From<KoreanConfigCompat> for KoreanConfig {
    fn from(c: KoreanConfigCompat) -> Self {
        let layout = match c.custom_layout {
            Some(ref s) if !s.is_empty() => s.clone(),
            _ => c.layout,
        };
        // 확정 단위 브리지: 명시 `commit_unit` 우선, 미지정이면 레거시
        // `word_commit: true` 를 `Word` 로 승격(구 config 의도 보존), 그 외 기본값.
        let commit_unit = match c.commit_unit {
            Some(u) => u,
            None if c.word_commit => CommitUnit::Word,
            None => CommitUnit::default(),
        };
        // 리눅스 마이그레이션: 구 버전은 전 플랫폼에서 word_mode_apps 를 ["winword.exe"]
        // 로 seed 했다. 리눅스에선 winword.exe 가 실행될 수 없어 무의미하므로, 값이 정확히
        // ["winword.exe"] 단일 원소면 사용자 의도가 아닌 구 기본값 잔재로 보고 빈 목록으로
        // 치환한다. Windows 는 winword.exe 가 실제 대상이므로 보존한다. 사용자가 명시한
        // 다른 목록(빈 목록 [] 이나 winword.exe 를 포함한 복수 항목)은 그대로 둔다.
        #[cfg(not(target_os = "windows"))]
        let word_mode_apps = if c.word_mode_apps.len() == 1 && c.word_mode_apps[0] == "winword.exe"
        {
            Vec::new()
        } else {
            c.word_mode_apps
        };
        #[cfg(target_os = "windows")]
        let word_mode_apps = c.word_mode_apps;
        // 구 키(`vowel_pull.unpack_lone_on_space`) 이관: `true` 만 `on` 으로 옮긴다.
        let mut vowel_pull = c.vowel_pull;
        let unpack_lone_double = match c.unpack_lone_double {
            Some(v) => v,
            None if vowel_pull.unpack_lone_on_space => UnpackLoneDouble::On,
            None => UnpackLoneDouble::Layout,
        };
        vowel_pull.unpack_lone_on_space = false;
        Self {
            layout: normalize_korean_layout_name(&layout),
            active_rule_sets: c.active_rule_sets,
            layout_rule_sets: c.layout_rule_sets,
            bidirectional_combine: c.bidirectional_combine,
            chord_window_ms: c.chord_window_ms,
            commit_unit,
            hanja_output_format: c.hanja_output_format,
            word_mode_apps,
            vowel_pull,
            unpack_lone_double,
            keypad_layout: c.keypad_layout.trim().to_string(),
            keypad_arrangement: c.keypad_arrangement,
            keypad_repeat_timeout_ms: if Self::is_valid_keypad_timeout(c.keypad_repeat_timeout_ms) {
                c.keypad_repeat_timeout_ms
            } else {
                0
            },
            keypad_popup: c.keypad_popup,
            keypad_popup_opacity: c.keypad_popup_opacity.clamp(50, 100),
        }
    }
}
