//! 내장 자판 프로필 — v1 자기 완결 JSON을 `include_str!`로 컴파일 시 임베드.
//!
//! Phase 6 이관 완료(2026-04-23): `docs/plans/new_keymaps/*.json` 드래프트가
//! `src/keystroke/keymap/`로 옮겨지고 `schema_version=1` 자기 완결 포맷으로 대체됨.
//! 기존 v0 fallback 경로(`build_combined_jamo_map`의 `None` 분기)는 사용자가
//! 직접 작성한 자체 v0 JSON을 위해서만 남는다.
//!
//! 쿼티형 세벌식(`ko_3bul_qwerty`)은 빌트인이 아닌 연구 자료로만 보존된다.
//! 사용하려면 `docs/references/keymaps/ko_3bul_qwerty_v2.json`을
//! `~/.config/unim/layouts/ko_3bul_qwerty.json`으로 복사. 설계 문서:
//! `docs/references/research/쿼티형 세벌식 초안 v2.md`.

/// 영어 QWERTY.
pub const EN_QWERTY: &str = include_str!("../keymap/en_qwerty.json");
/// 영어 Dvorak.
pub const EN_DVORAK: &str = include_str!("../keymap/en_dvorak.json");
/// 영어 Colemak.
pub const EN_COLEMAK: &str = include_str!("../keymap/en_colemak.json");
/// 영어 Colemak-DH.
pub const EN_COLEMAK_DH: &str = include_str!("../keymap/en_colemak_dh.json");
/// 영어 Workman.
pub const EN_WORKMAN: &str = include_str!("../keymap/en_workman.json");
/// 한국어 2벌식 표준.
pub const KO_2BULSTD: &str = include_str!("../keymap/ko_2bulstd.json");
pub const KO_2BUL_NOSHIFT: &str = include_str!("../keymap/ko_2bul_noshift.json");
/// 한국어 세벌식 390.
pub const KO_3BUL390: &str = include_str!("../keymap/ko_3bul390.json");
/// 한국어 세벌식 최종(391).
pub const KO_3BUL391: &str = include_str!("../keymap/ko_3bul391.json");
/// 한국어 세벌식 순아래(noshift).
pub const KO_3BUL_NOSHIFT: &str = include_str!("../keymap/ko_3bul_noshift.json");
/// 한국어 안마태 자판 (2003) — v3 모아치기 schema.
pub const KO_3BUL_ANMATAE: &str = include_str!("../keymap/ko_3bul_anmatae.json");
/// 팥알의 갈마들이 자판 — 배열·낱자 조합 규칙을 제작자 허락을 받아 MIT 로 싣는다(`NOTICE`).
pub const KO_3BUL_P3: &str = include_str!("../keymap/ko_3bul_p3.json");
/// 3-P3 과 한글 배열이 같고 숫자가 두 줄인 자판.
pub const KO_3BUL_P2: &str = include_str!("../keymap/ko_3bul_p2.json");
/// 신세벌식 P2.
pub const KO_3BUL_SIN3_P2: &str = include_str!("../keymap/ko_3bul_sin3_p2.json");
/// 3-87 — 공병우 (1980년대). 출처는 자판 파일과 `NOTICE`.
pub const KO_3BUL_87: &str = include_str!("../keymap/ko_3bul_87.json");
/// 3-89 — 한글 문화원 (1989). 출처는 자판 파일과 `NOTICE`.
pub const KO_3BUL_89: &str = include_str!("../keymap/ko_3bul_89.json");
/// 안종혁 순아래 — 안종혁 (1990). 출처는 자판 파일과 `NOTICE`.
pub const KO_3BUL_SUN1990: &str = include_str!("../keymap/ko_3bul_sun1990.json");
/// 3-95 (김창용) — 김창용 (1995). 출처는 자판 파일과 `NOTICE`.
pub const KO_3BUL_95: &str = include_str!("../keymap/ko_3bul_95.json");
/// 3-2011 — 팥알 (pat.im). 출처는 자판 파일과 `NOTICE`.
pub const KO_3BUL_2011: &str = include_str!("../keymap/ko_3bul_2011.json");
/// 3-2012 — 팥알 (pat.im). 출처는 자판 파일과 `NOTICE`.
pub const KO_3BUL_2012: &str = include_str!("../keymap/ko_3bul_2012.json");
/// 한글문화원 314 — 한글문화원 (2014). 출처는 자판 파일과 `NOTICE`.
pub const KO_3BUL_314: &str = include_str!("../keymap/ko_3bul_314.json");
/// 3-2014 — 팥알 (pat.im). 출처는 자판 파일과 `NOTICE`.
pub const KO_3BUL_2014: &str = include_str!("../keymap/ko_3bul_2014.json");
/// 3-2015 — 소인배 (2015). 출처는 자판 파일과 `NOTICE`.
pub const KO_3BUL_2015: &str = include_str!("../keymap/ko_3bul_2015.json");
/// 3-2015M — 메탈리쟈 (2015). 출처는 자판 파일과 `NOTICE`.
pub const KO_3BUL_2015M: &str = include_str!("../keymap/ko_3bul_2015m.json");
/// 3-2015P — 팥알 (pat.im). 출처는 자판 파일과 `NOTICE`.
pub const KO_3BUL_2015P: &str = include_str!("../keymap/ko_3bul_2015p.json");
/// 3-18Na — 나빌레라 (2018). 출처는 자판 파일과 `NOTICE`.
pub const KO_3BUL_18NA: &str = include_str!("../keymap/ko_3bul_18na.json");
/// 신세벌식 1995 — 신광조 (1995). 출처는 자판 파일과 `NOTICE`.
pub const KO_3BUL_SIN3_1995: &str = include_str!("../keymap/ko_3bul_sin3_1995.json");
/// 신세벌식 2003 — 박경남 (2003). 출처는 자판 파일과 `NOTICE`.
pub const KO_3BUL_SIN3_2003: &str = include_str!("../keymap/ko_3bul_sin3_2003.json");
/// 신세벌식 2012 — 팥알 (pat.im). 출처는 자판 파일과 `NOTICE`.
pub const KO_3BUL_SIN3_2012: &str = include_str!("../keymap/ko_3bul_sin3_2012.json");
/// 신세벌식 2015 — 소인배 (2015). 출처는 자판 파일과 `NOTICE`.
pub const KO_3BUL_SIN3_2015: &str = include_str!("../keymap/ko_3bul_sin3_2015.json");

/// 내장 프로필 정식 이름 목록 (로더 조회·CLI `layout list`용).
pub const BUILTIN_NAMES: [&str; 30] = [
    "en_qwerty",
    "en_dvorak",
    "en_colemak",
    "en_colemak_dh",
    "en_workman",
    "ko_2bulstd",
    "ko_2bul_noshift",
    "ko_3bul390",
    "ko_3bul391",
    "ko_3bul_noshift",
    "ko_3bul_anmatae",
    "ko_3bul_p3",
    "ko_3bul_p2",
    "ko_3bul_sin3_p2",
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

/// `name` 또는 `src/keystroke/mod.rs:17-30`의 별칭(`2bul`/`390`/`3bul391` 등)으로
/// 내장 프로필 JSON을 조회. 기존 `get_keymap_json` 별칭 규약을 그대로 따라가
/// Phase 2에서 로더가 교체 투입될 때 호출 호환을 유지한다.
#[must_use]
pub fn get_builtin_json(name: &str) -> Option<&'static str> {
    match name {
        "en_qwerty" | "qwerty" => Some(EN_QWERTY),
        "en_dvorak" | "dvorak" => Some(EN_DVORAK),
        "en_colemak" | "colemak" => Some(EN_COLEMAK),
        "en_colemak_dh" | "colemak_dh" => Some(EN_COLEMAK_DH),
        "en_workman" | "workman" => Some(EN_WORKMAN),
        "ko_2bulstd" | "2bulstd" | "2bul" => Some(KO_2BULSTD),
        "ko_2bul_noshift" | "2bul_noshift" => Some(KO_2BUL_NOSHIFT),
        "ko_3bul390" | "3bul390" | "390" => Some(KO_3BUL390),
        "ko_3bul391" | "3bul391" | "391" => Some(KO_3BUL391),
        "ko_3bul_noshift" | "3bul_noshift" | "noshift" => Some(KO_3BUL_NOSHIFT),
        "ko_3bul_anmatae" | "ko_anmatae" | "anmatae" | "anmatae_2003" => Some(KO_3BUL_ANMATAE),
        "ko_3bul_p3" => Some(KO_3BUL_P3),
        "ko_3bul_p2" => Some(KO_3BUL_P2),
        "ko_3bul_sin3_p2" => Some(KO_3BUL_SIN3_P2),
        "ko_3bul_87" => Some(KO_3BUL_87),
        "ko_3bul_89" => Some(KO_3BUL_89),
        "ko_3bul_sun1990" => Some(KO_3BUL_SUN1990),
        "ko_3bul_95" => Some(KO_3BUL_95),
        "ko_3bul_2011" => Some(KO_3BUL_2011),
        "ko_3bul_2012" => Some(KO_3BUL_2012),
        "ko_3bul_314" => Some(KO_3BUL_314),
        "ko_3bul_2014" => Some(KO_3BUL_2014),
        "ko_3bul_2015" => Some(KO_3BUL_2015),
        "ko_3bul_2015m" => Some(KO_3BUL_2015M),
        "ko_3bul_2015p" => Some(KO_3BUL_2015P),
        "ko_3bul_18na" => Some(KO_3BUL_18NA),
        "ko_3bul_sin3_1995" => Some(KO_3BUL_SIN3_1995),
        "ko_3bul_sin3_2003" => Some(KO_3BUL_SIN3_2003),
        "ko_3bul_sin3_2012" => Some(KO_3BUL_SIN3_2012),
        "ko_3bul_sin3_2015" => Some(KO_3BUL_SIN3_2015),
        _ => None,
    }
}
