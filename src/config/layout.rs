//! 한글·영문 자판 이름과 표시 이름, 키 라벨


/// 한국어 키보드 레이아웃 식별자 — 자판 프로필 이름을 담는 문자열 래퍼.
///
/// 레거시 시절 enum(`Dubeolsik` / `Sebeolsik390` / ...)이었던 필드를 Phase 8에서
/// 문자열로 통합. 내장 4종은 `ko_2bulstd`·`ko_3bul390`·`ko_3bul391`·`ko_3bul_noshift`,
/// 사용자 정의는 `~/.config/unim/layouts/<name>.json` 파일의 `name` 필드.
///
/// YAML 역직렬화 시 `normalize_korean_layout_name`을 거쳐 레거시 enum 값
/// (`Dubeolsik` 등)과 별칭(`2bul` 등)을 모두 수용한다. 이는 *config 값 정규화*이며,
/// *프로필 JSON 스키마*와는 무관하다 (v0 layout profile JSON은 0.2.0+ 거부 — 별도
/// `LoadError::UnsupportedSchema`).
pub type KoreanLayout = String;

/// 내장 한국어 자판의 정식 이름(레지스트리 키).
pub const KOREAN_LAYOUT_DUBEOLSIK: &str = "ko_2bulstd";

pub const KOREAN_LAYOUT_DUBEOLSIK_NOSHIFT: &str = "ko_2bul_noshift";

pub const KOREAN_LAYOUT_SEBEOLSIK_390: &str = "ko_3bul390";

pub const KOREAN_LAYOUT_SEBEOLSIK_391: &str = "ko_3bul391";

pub const KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT: &str = "ko_3bul_noshift";

pub const KOREAN_LAYOUT_3P3: &str = "ko_3bul_p3";

pub const KOREAN_LAYOUT_3P2: &str = "ko_3bul_p2";

pub const KOREAN_LAYOUT_SIN3_P2: &str = "ko_3bul_sin3_p2";

/// 내장 한국어 자판(안마태 제외 24종). 표시용·CLI 나열·Windows 폴백 설정창·C API 에 사용.
///
/// 0.2.0+: 쿼티형 세벌식(`ko_3bul_qwerty`)은 빌트인에서 제거되어 연구 자료로만
/// 보존된다. 사용자가 직접 사용하려면 `docs/references/keymaps/ko_3bul_qwerty.json`
/// 을 `~/.config/unim/layouts/`에 복사.
pub const KOREAN_LAYOUT_BUILTINS: &[&str] = &[
    KOREAN_LAYOUT_DUBEOLSIK,
    KOREAN_LAYOUT_DUBEOLSIK_NOSHIFT,
    KOREAN_LAYOUT_SEBEOLSIK_390,
    KOREAN_LAYOUT_SEBEOLSIK_391,
    KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT,
    KOREAN_LAYOUT_3P3,
    KOREAN_LAYOUT_3P2,
    KOREAN_LAYOUT_SIN3_P2,
    "ko_3bul_87",
    "ko_3bul_89",
    "ko_3bul_sun1990",
    "ko_3bul_95",
    "ko_3bul_2011",
    "ko_3bul_2012",
    "ko_3bul_314",
    "ko_3bul_2014",
    "ko_3bul_2015",
    "ko_3bul_2015m",
    "ko_3bul_2015p",
    "ko_3bul_18na",
    "ko_3bul_sin3_1995",
    "ko_3bul_sin3_2003",
    "ko_3bul_sin3_2012",
    "ko_3bul_sin3_2015",
];

/// 레거시 enum 이름·별칭을 내장 정식 이름으로 승격한다.
///
/// 예: `"Dubeolsik"`·`"2bul"`·`"2bulstd"` → `"ko_2bulstd"`. 이미 정식 이름이거나
/// 매칭 대상이 없으면 입력을 그대로 반환(사용자 프로필 이름 허용).
#[must_use]
pub fn normalize_korean_layout_name(raw: &str) -> String {
    match raw {
        "Dubeolsik" | "2bul" | "2bulstd" => KOREAN_LAYOUT_DUBEOLSIK.to_string(),
        "2bul_noshift" => KOREAN_LAYOUT_DUBEOLSIK_NOSHIFT.to_string(),
        "Sebeolsik390" | "390" | "3bul390" => KOREAN_LAYOUT_SEBEOLSIK_390.to_string(),
        "Sebeolsik391" | "391" | "3bul391" => KOREAN_LAYOUT_SEBEOLSIK_391.to_string(),
        "SebeolsikNoShift" | "noshift" | "3bul_noshift" => {
            KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT.to_string()
        }
        other => other.to_string(),
    }
}

/// 세벌식 계열 자판인지 판정. `ko_3bul*` 또는 `3bul*` 접두 또는 명시 리스트 매칭.
#[must_use]
pub fn is_sebeolsik_layout(name: &str) -> bool {
    matches!(
        name,
        "Sebeolsik390"
            | "Sebeolsik391"
            | "SebeolsikNoShift"
            | "390"
            | "391"
            | "noshift"
            | "ko_anmatae"
            | "anmatae"
            | "anmatae_2003"
    ) || name.starts_with("ko_3bul")
        || name.starts_with("3bul")
}

/// 내장 자판의 한국어 표시 레이블.
///
/// 반환값이 `""`이면 "내장이 아님"(= 사용자 프로필). GUI는 프로필 metadata의
/// `display_name`을 resolve 해야 한다.
#[must_use]
pub fn korean_layout_display_name(name: &str) -> &'static str {
    match normalize_korean_layout_name(name).as_str() {
        KOREAN_LAYOUT_DUBEOLSIK => "두벌식 표준",
        KOREAN_LAYOUT_DUBEOLSIK_NOSHIFT => "두벌식 순아래",
        KOREAN_LAYOUT_SEBEOLSIK_390 => "세벌식 390",
        KOREAN_LAYOUT_SEBEOLSIK_391 => "세벌식 최종",
        KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT => "세벌식 순아래",
        KOREAN_LAYOUT_3P3 => "3-P3",
        KOREAN_LAYOUT_3P2 => "3-P2",
        KOREAN_LAYOUT_SIN3_P2 => "신세벌식 P2",
        "ko_3bul_87" => "3-87",
        "ko_3bul_89" => "3-89",
        "ko_3bul_sun1990" => "안종혁 순아래",
        "ko_3bul_95" => "3-95 (김창용)",
        "ko_3bul_2011" => "3-2011",
        "ko_3bul_2012" => "3-2012",
        "ko_3bul_314" => "한글문화원 314",
        "ko_3bul_2014" => "3-2014",
        "ko_3bul_2015" => "3-2015",
        "ko_3bul_2015m" => "3-2015M",
        "ko_3bul_2015p" => "3-2015P",
        "ko_3bul_18na" => "3-18Na",
        "ko_3bul_sin3_1995" => "신세벌식 1995",
        "ko_3bul_sin3_2003" => "신세벌식 2003",
        "ko_3bul_sin3_2012" => "신세벌식 2012",
        "ko_3bul_sin3_2015" => "신세벌식 2015",
        _ => "",
    }
}

/// 영어 키보드 레이아웃 식별자 — 자판 프로필 이름을 담는 문자열 래퍼.
///
/// 레거시 시절 enum(`Qwerty` / `Dvorak` / ...)이었던 필드를 Phase 9에서
/// 문자열로 통합. 내장 5종은 `qwerty`·`dvorak`·`colemak`·`colemak_dh`·`workman`.
///
/// YAML 역직렬화 시 `EnglishConfigCompat`을 거쳐 레거시 enum 값(`Qwerty` 등)을
/// 소문자 내장 이름으로 승격한다. 타입 호환을 위해 String 별칭으로 노출.
pub type EnglishLayout = String;

/// 내장 영어 자판의 정식 이름.
pub const ENGLISH_LAYOUT_QWERTY: &str = "qwerty";

pub const ENGLISH_LAYOUT_DVORAK: &str = "dvorak";

pub const ENGLISH_LAYOUT_COLEMAK: &str = "colemak";

pub const ENGLISH_LAYOUT_COLEMAK_DH: &str = "colemak_dh";

pub const ENGLISH_LAYOUT_WORKMAN: &str = "workman";

/// 내장 영어 자판 5종.
pub const ENGLISH_LAYOUT_BUILTINS: &[&str] = &[
    ENGLISH_LAYOUT_QWERTY,
    ENGLISH_LAYOUT_DVORAK,
    ENGLISH_LAYOUT_COLEMAK,
    ENGLISH_LAYOUT_COLEMAK_DH,
    ENGLISH_LAYOUT_WORKMAN,
];

/// 레거시 enum 이름을 소문자 내장 이름으로 승격한다. 알 수 없는 값은 pass-through.
#[must_use]
pub fn normalize_english_layout_name(raw: &str) -> String {
    match raw {
        "Qwerty" => ENGLISH_LAYOUT_QWERTY.to_string(),
        "Dvorak" => ENGLISH_LAYOUT_DVORAK.to_string(),
        "Colemak" => ENGLISH_LAYOUT_COLEMAK.to_string(),
        "ColemakDh" | "colemak-dh" => ENGLISH_LAYOUT_COLEMAK_DH.to_string(),
        "Workman" => ENGLISH_LAYOUT_WORKMAN.to_string(),
        other => other.to_string(),
    }
}

/// 내장 영어 자판의 keymap JSON 파일명. 내장이 아니면 입력을 그대로 반환
/// (사용자 프로필 이름이 곧 파일명 stem인 경우를 위해).
#[must_use]
pub fn english_layout_keymap_name(name: &str) -> String {
    let normalized = normalize_english_layout_name(name);
    match normalized.as_str() {
        ENGLISH_LAYOUT_QWERTY => "en_qwerty".to_string(),
        ENGLISH_LAYOUT_DVORAK => "en_dvorak".to_string(),
        ENGLISH_LAYOUT_COLEMAK => "en_colemak".to_string(),
        ENGLISH_LAYOUT_COLEMAK_DH => "en_colemak_dh".to_string(),
        ENGLISH_LAYOUT_WORKMAN => "en_workman".to_string(),
        _ => normalized,
    }
}

/// 내장 영어 자판의 표시 레이블. 사용자 프로필이면 빈 문자열 — GUI는
/// 프로필 metadata의 `display_name`을 resolve 해야 한다.
#[must_use]
pub fn english_layout_display_name(name: &str) -> &'static str {
    match normalize_english_layout_name(name).as_str() {
        ENGLISH_LAYOUT_QWERTY => "QWERTY",
        ENGLISH_LAYOUT_DVORAK => "Dvorak",
        ENGLISH_LAYOUT_COLEMAK => "Colemak",
        ENGLISH_LAYOUT_COLEMAK_DH => "Colemak-DH",
        ENGLISH_LAYOUT_WORKMAN => "Workman",
        _ => "",
    }
}

/// 내장 영어 자판의 상단 행(2nd row) 앞 9개 키 레이블 — 특수문자 팝업 헤더용.
/// 내장이 아니면 빈 문자열.
#[must_use]
pub fn english_layout_top_row_labels(name: &str) -> &'static str {
    match normalize_english_layout_name(name).as_str() {
        ENGLISH_LAYOUT_QWERTY => "QWERTYUIO",
        ENGLISH_LAYOUT_DVORAK => "',.PYFGCR",
        ENGLISH_LAYOUT_COLEMAK => "QWFPGJLUY",
        ENGLISH_LAYOUT_COLEMAK_DH => "QWFPBJLUY",
        ENGLISH_LAYOUT_WORKMAN => "QDRWBJFUP",
        _ => "",
    }
}

/// 내장 영어 자판의 홈 행(3rd row) 앞 9개 키 레이블 — 이모지 카테고리 단축키 표시용.
/// 물리 키 위치 (qwerty 의 ASDFGHJKL) 는 `KeyCode::A..L` 로 고정 매핑되며, 본 함수는
/// 사용자에게 보일 레이블만 레이아웃에 따라 변환한다.
/// 내장이 아니면 빈 문자열.
#[must_use]
pub fn english_layout_home_row_labels(name: &str) -> &'static str {
    match normalize_english_layout_name(name).as_str() {
        ENGLISH_LAYOUT_QWERTY => "ASDFGHJKL",
        ENGLISH_LAYOUT_DVORAK => "AOEUIDHTN",
        ENGLISH_LAYOUT_COLEMAK => "ARSTDHNEI",
        ENGLISH_LAYOUT_COLEMAK_DH => "ARSTGMNEI",
        ENGLISH_LAYOUT_WORKMAN => "ASHTGYNEO",
        _ => "",
    }
}
