//! 입력 상태·확정 단위 같은 기본 열거형

use serde::{Deserialize, Serialize};

/// 입력 카테고리 (한국어/영어)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(C)]
pub enum InputCategory {
    /// 한국어 (Korean) 입력 모드
    Korean,
    /// 영어 (English) 입력 모드
    #[default]
    English,
}

/// 입력 모드 공유 방식
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(C)]
pub enum ModeSharingMode {
    /// 모든 앱/창이 동일한 한/영 상태를 공유 (기본). 어떤 context 에서 한/영 토글이
    /// 일어나면 `default_category` 및 모든 활성 context 의 `input_category` 가 동기화됨
    /// — 같은 앱 안 여러 윈도우 간 모드 일관성 보장.
    #[default]
    Global,
    /// 각 앱이 독립적인 한/영 상태를 유지. `window_id` 의 ':' 앞부분으로 앱 식별.
    PerApp,
}

impl ModeSharingMode {
    /// 표시용 레이블을 반환합니다.
    #[must_use]
    pub fn display_name(&self) -> &'static str {
        match self {
            ModeSharingMode::Global => "전역 공유",
            ModeSharingMode::PerApp => "앱별 독립",
        }
    }

    /// 사용 가능한 모든 모드를 반환합니다.
    #[must_use]
    pub fn all() -> &'static [ModeSharingMode] {
        &[ModeSharingMode::Global, ModeSharingMode::PerApp]
    }
}

/// 조합 확정 단위 — 음절/단어/스마트.
///
/// preedit 을 어느 경계까지 유지하다 commit 할지 결정한다.
/// - `Syllable`: 음절이 완성되면 즉시 확정.
/// - `Word`: 단어 경계(공백/문장부호)까지 preedit 으로 누적 — 자동교정이
///   조합 전체를 `SetText` 로 치환할 수 있게 한다 (`accumulate_word` 코어 substrate).
/// - `Smart`: 문맥에 따라 음절/단어 단위를 자동 선택 (기본값 — 아래 `Smart` 설명 참고).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(C)]
pub enum CommitUnit {
    /// 음절 단위 확정. 한 음절이 완성되면 즉시 commit.
    Syllable,
    /// 단어 단위 확정. 단어 경계까지 preedit 으로 누적.
    Word,
    /// 스마트 (기본) — 문맥(앱)에 따라 음절/단어 단위를 자동 선택. 현재 보수적
    /// 정책으로 MS Word(winword.exe) 등 협조 앱만 단어 단위, 그 외는 음절 단위.
    ///
    /// 기본값을 `Smart` 로 둔 이유: TSF 게이트가 설정을 무시하고 winword 만 단어
    /// 모드로 하드코딩하던 종전 출고 동작과 바이트 동일하게 보존하기 위함이다
    /// (`Syllable` 기본이면 실측 중이던 Word 자동교정이 기본 OFF 로 회귀).
    /// `#[repr(C)]` 판별자 순서(Syllable=0/Word=1/Smart=2)는 불변 — 변형 재배치 없이
    /// `#[default]` 위치만 이동.
    #[default]
    Smart,
}

impl CommitUnit {
    /// 표시용 레이블을 반환합니다.
    #[must_use]
    pub fn display_name(&self) -> &'static str {
        match self {
            CommitUnit::Syllable => "음절 단위",
            CommitUnit::Word => "단어 단위",
            CommitUnit::Smart => "스마트",
        }
    }

    /// 사용 가능한 모든 확정 단위를 반환합니다.
    #[must_use]
    pub fn all() -> &'static [CommitUnit] {
        &[CommitUnit::Syllable, CommitUnit::Word, CommitUnit::Smart]
    }
}

/// 홀로 쌍자음 풀어쓰기 사용자 선택 — 같은 자음을 연타해 만든 쌍초성 하나만 조합 중일 때
/// Space 를 치면 낱자음 둘로 풀어 확정할지 정한다(`ㄱㄱ` + Space = `ㄱㄱ `).
///
/// 활성 조합에 `X+X=쌍초성` 이 없는 자판에서는 어느 값이든 풀어쓰기가 일어나지 않는다.
/// 직렬화 값은 소문자(`layout`·`on`·`off`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UnpackLoneDouble {
    /// 자판 명세(`unpack_lone_double_on_space`)를 따른다 (기본).
    #[default]
    Layout,
    /// 자판 명세와 무관하게 켠다.
    On,
    /// 자판 명세와 무관하게 끈다.
    Off,
}

impl UnpackLoneDouble {
    /// 설정 문자열(`layout`·`on`·`off`, 대소문자 무시)을 읽는다.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "layout" => Some(Self::Layout),
            "on" => Some(Self::On),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    /// 설정 문자열.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Layout => "layout",
            Self::On => "on",
            Self::Off => "off",
        }
    }

    /// 한글 컨텍스트에 넘기는 값: `None` = 자판 명세를 따름, `Some(켬/끔)` = 강제.
    #[must_use]
    pub fn as_override(&self) -> Option<bool> {
        match self {
            Self::Layout => None,
            Self::On => Some(true),
            Self::Off => Some(false),
        }
    }

    /// 사용 가능한 모든 값을 반환합니다.
    #[must_use]
    pub fn all() -> &'static [UnpackLoneDouble] {
        &[Self::Layout, Self::On, Self::Off]
    }
}

/// 키패드 자판을 숫자패드에 놓는 방법. 휴대폰은 맨 윗줄이 1·2·3, 숫자패드는 7·8·9 라 둘이 어긋난다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeypadArrangement {
    /// 자리를 맞춘다: 숫자패드 맨 윗줄(7·8·9)이 휴대폰 맨 윗줄(1·2·3) 구실을 한다 (기본).
    #[default]
    Position,
    /// 숫자를 맞춘다: 숫자패드 1 이 휴대폰 1 구실을 한다 (줄이 위아래로 뒤집힌다).
    Digit,
}

impl KeypadArrangement {
    /// 설정 문자열(`position`·`digit`, 대소문자 무시)을 읽는다.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "position" => Some(Self::Position),
            "digit" => Some(Self::Digit),
            _ => None,
        }
    }

    /// 설정 문자열.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Position => "position",
            Self::Digit => "digit",
        }
    }

    /// 사용 가능한 모든 값을 반환합니다.
    #[must_use]
    pub fn all() -> &'static [KeypadArrangement] {
        &[Self::Position, Self::Digit]
    }
}

/// 한자 출력 형식 — 한자 팝업에서 확정할 때 삽입하는 문자열의 서식.
///
/// 단음절 변환과 한자 단어 변환 모두 동일하게 적용된다.
/// - `Hanja` (기본): 한자만 삽입 — 종전 동작, 무회귀.
/// - `HangulHanja`: 한글 뒤 괄호로 한자를 병기 — `대한민국(大韓民國)`.
/// - `HanjaHangul`: 한자 뒤 괄호로 한글을 병기 — `大韓民國(대한민국)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(C)]
pub enum HanjaOutputFormat {
    /// 한자만 삽입한다 (기본, 종전 동작과 바이트 동일).
    #[default]
    Hanja,
    /// 한글 뒤 괄호로 한자를 병기한다 — `한글(漢字)`.
    HangulHanja,
    /// 한자 뒤 괄호로 한글을 병기한다 — `漢字(한글)`.
    HanjaHangul,
}

impl HanjaOutputFormat {
    /// 병기 시 여는/닫는 괄호. 반각 고정(전각 전환 옵션이 생기면 이 상수만 교체).
    pub const OPEN: &'static str = "(";
    pub const CLOSE: &'static str = ")";

    /// 표시용 레이블을 반환합니다. 코어 폴백 라벨이며, UI 는 i18n 로케일 문자열을 쓴다.
    #[must_use]
    pub fn display_name(&self) -> &'static str {
        match self {
            HanjaOutputFormat::Hanja => "한자만",
            HanjaOutputFormat::HangulHanja => "한글(한자)",
            HanjaOutputFormat::HanjaHangul => "한자(한글)",
        }
    }

    /// 사용 가능한 모든 출력 형식을 반환합니다.
    #[must_use]
    pub fn all() -> &'static [HanjaOutputFormat] {
        &[
            HanjaOutputFormat::Hanja,
            HanjaOutputFormat::HangulHanja,
            HanjaOutputFormat::HanjaHangul,
        ]
    }

    /// 한글·한자 표제어로부터 이 형식의 확정 문자열을 조립합니다.
    #[must_use]
    pub fn render(&self, hangul: &str, hanja: &str) -> String {
        match self {
            HanjaOutputFormat::Hanja => hanja.to_string(),
            HanjaOutputFormat::HangulHanja => {
                format!("{hangul}{}{hanja}{}", Self::OPEN, Self::CLOSE)
            }
            HanjaOutputFormat::HanjaHangul => {
                format!("{hanja}{}{hangul}{}", Self::OPEN, Self::CLOSE)
            }
        }
    }
}

/// 입력 필드의 목적 (Content Type Hint)
///
/// 프론트엔드가 감지한 입력 필드의 용도를 나타냅니다.
/// Password/Pin 필드에서는 한글 모드를 자동으로 차단합니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(u32)]
pub enum ContentPurpose {
    /// 일반 텍스트 입력
    #[default]
    Normal = 0,
    /// 비밀번호 입력 (한글 차단)
    Password = 1,
    /// PIN 입력 (한글 차단)
    Pin = 2,
    /// 이메일 주소 입력
    Email = 3,
    /// 숫자 입력
    Number = 4,
    /// URL 입력
    Url = 5,
    /// 터미널 입력
    Terminal = 6,
}

impl ContentPurpose {
    /// u32 값에서 변환합니다.
    #[must_use]
    pub fn from_u32(value: u32) -> Self {
        match value {
            1 => ContentPurpose::Password,
            2 => ContentPurpose::Pin,
            3 => ContentPurpose::Email,
            4 => ContentPurpose::Number,
            5 => ContentPurpose::Url,
            6 => ContentPurpose::Terminal,
            // 0(Normal)과 모르는 값
            _ => ContentPurpose::Normal,
        }
    }

    /// 한글 입력을 차단해야 하는 목적인지 확인합니다.
    #[must_use]
    pub fn should_block_hangul(&self) -> bool {
        matches!(self, ContentPurpose::Password | ContentPurpose::Pin)
    }
}
