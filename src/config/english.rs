//! 영문 엔진 설정

use serde::{Deserialize, Serialize};
use super::layout::{ENGLISH_LAYOUT_QWERTY, EnglishLayout, normalize_english_layout_name};

/// 영어 엔진 설정
///
/// Phase 9에서 `layout` 필드가 enum → String. 레거시 YAML(`layout: Qwerty`)은
/// `EnglishConfigCompat`을 거쳐 자동 정규화.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, from = "EnglishConfigCompat")]
pub struct EnglishConfig {
    /// 영어 키보드 레이아웃 프로필 이름(레지스트리 키). 기본값 `qwerty`.
    pub layout: EnglishLayout,
    /// 다이렉트 입력 선호
    ///
    /// 예약 필드 — 현재 소비처 없음(v0.4.x, UX-SHARED-04). 제거는 config
    /// 스키마 변경(엔진·GUI·CLI 3지점 동시 수정 필요)이므로 마이너 릴리스에서
    /// 처리한다.
    pub preferred_direct: bool,
    /// 숫자패드로 영문을 친다(휴대폰 글쇠판처럼 거듭 누르기). 기본 끔.
    ///
    /// 글쇠 자리(`keypad_arrangement`)·새 글자로 볼 시간·팝업은 한글 숫자패드 설정을 함께 쓴다.
    pub keypad: bool,
}

impl Default for EnglishConfig {
    fn default() -> Self {
        Self {
            layout: ENGLISH_LAYOUT_QWERTY.to_string(),
            preferred_direct: true,
            keypad: false,
        }
    }
}

/// 역직렬화 호환 레이어 — 레거시 enum 이름(`Qwerty` 등)을 소문자 내장 이름으로 승격.
#[derive(Deserialize)]
#[serde(default)]
struct EnglishConfigCompat {
    pub(super) layout: String,
    pub(super) preferred_direct: bool,
    pub(super) keypad: bool,
}

impl Default for EnglishConfigCompat {
    fn default() -> Self {
        Self {
            layout: ENGLISH_LAYOUT_QWERTY.to_string(),
            preferred_direct: true,
            keypad: false,
        }
    }
}

impl From<EnglishConfigCompat> for EnglishConfig {
    fn from(c: EnglishConfigCompat) -> Self {
        Self {
            layout: normalize_english_layout_name(&c.layout),
            preferred_direct: c.preferred_direct,
            keypad: c.keypad,
        }
    }
}
