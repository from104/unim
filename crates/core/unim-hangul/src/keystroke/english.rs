//! 영문 자판 해석 — 내장과 사용자 자판(`~/.config/unim/layouts/`)을 같은 규칙으로 읽는다.
//!
//! 엔진·자동 오타 교정·팝업 라벨·CLI·설정 앱이 모두 여기서 나온 배열을 쓴다. 한 곳이라도 따로 읽으면
//! 화면에 들어간 글자와 교정이 기억한 글자가 어긋난다.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use super::keyboard_map::EnglishKeymap;
use super::profile::{KeyLayout, LayoutProfile, ProfileRegistry, parse_profile_str, user_dir_fingerprint};
use super::{EN_QWERTY, get_keymap_json, layout_doc, resolve_user_profile};
use crate::keycode::KeyCode as K;
use crate::layout::{ENGLISH_LAYOUT_BUILTINS, english_layout_keymap_name};

const QWERTY: &str = "en_qwerty";

fn is_builtin(keymap_name: &str) -> bool {
    ENGLISH_LAYOUT_BUILTINS.iter().any(|b| english_layout_keymap_name(b) == keymap_name)
}

fn builtin_profile(keymap_name: &str) -> LayoutProfile {
    let json = if is_builtin(keymap_name) { get_keymap_json(keymap_name) } else { EN_QWERTY };
    parse_profile_str(json).expect("내장 영문 자판은 늘 읽힌다")
}

/// 빈 글쇠와 모자란 줄을 QWERTY 글자로 채운다. 빈 채로 두면 그 글쇠만 앱이 직접 받아
/// 교정이 아는 글과 화면의 글이 달라지고, 줄이 없으면 한글 키 맵을 만들 수 없다.
fn fill_blanks(layout: &mut KeyLayout) {
    let qwerty = builtin_profile(QWERTY).layout;
    for (rows, base) in [(&mut layout.lower, qwerty.lower), (&mut layout.upper, qwerty.upper)] {
        for (row, base) in [
            (&mut rows.row1, base.row1),
            (&mut rows.row2, base.row2),
            (&mut rows.row3, base.row3),
            (&mut rows.row4, base.row4),
        ] {
            for (i, key) in base.into_iter().enumerate() {
                match row.get_mut(i) {
                    Some(cell) if cell.trim().is_empty() => *cell = key,
                    Some(_) => {}
                    None => row.push(key),
                }
            }
        }
    }
}

/// 설정값이나 키맵 이름으로 영문 자판을 찾는다. 상속을 풀고 빈 글쇠를 채운 자판을 돌려준다.
///
/// 없는 이름, 읽지 못한 파일, 한글 자판 이름은 QWERTY 다. QWERTY 자체는 사용자 파일로 가릴 수 없다
/// (`KeyCode::to_char` 의 고정 표와 `key_meta` 글쇠 이름의 기준이다).
#[must_use]
pub fn resolve_english_layout(registry: &ProfileRegistry, name: &str) -> LayoutProfile {
    let name = english_layout_keymap_name(name);
    let user = (name != QWERTY).then(|| resolve_user_profile(registry, &name)).flatten();
    match user.filter(|p| p.language == "english") {
        Some(mut p) => {
            fill_blanks(&mut p.layout);
            p
        }
        None => builtin_profile(&name),
    }
}

/// [`resolve_english_layout`] 을 자판 맵 생성기가 읽는 `{"layout": ...}` 문서로.
#[must_use]
pub fn english_layout_doc(registry: &ProfileRegistry, name: &str) -> serde_json::Value {
    layout_doc(&resolve_english_layout(registry, name))
}

/// 고를 수 있는 사용자 영문 자판(이름순). 내장 이름을 가리는 파일은 내장 자리에 나오므로 뺀다.
#[must_use]
pub fn user_english_layouts(registry: &ProfileRegistry) -> Vec<LayoutProfile> {
    registry
        .user_names()
        .into_iter()
        .filter(|n| !is_builtin(&english_layout_keymap_name(n)))
        // 엔진과 같은 해석: 상속할 자판이 없어도 쓰이고, 명세를 어긴 자판은 쓰이지 않는다.
        .filter(|n| registry.find_raw(n).is_some_and(|p| p.language == "english"))
        .filter_map(|n| resolve_user_profile(registry, &n))
        .collect()
}

impl EnglishKeymap {
    /// 설정의 영문 자판 이름으로 만든다.
    #[must_use]
    pub fn for_layout(registry: &ProfileRegistry, name: &str) -> Self {
        Self::from_value(&english_layout_doc(registry, name))
    }

    /// 같은 글자를 내는 자리가 둘 이상인가. 이때는 글자만 보고 글쇠와 Shift 를 알 수 없다.
    #[must_use]
    pub fn has_shared_chars(&self) -> bool {
        !self.shared.is_empty()
    }

    /// 특수문자 팝업의 열 라벨(QWERTY 의 Q–O 자리).
    #[must_use]
    pub fn top_row_labels(&self) -> String {
        self.labels([K::Q, K::W, K::E, K::R, K::T, K::Y, K::U, K::I, K::O])
    }

    /// 이모지 분류 단축키 라벨(QWERTY 의 A–L 자리).
    #[must_use]
    pub fn home_row_labels(&self) -> String {
        self.labels([K::A, K::S, K::D, K::F, K::G, K::H, K::J, K::K, K::L])
    }

    /// 글쇠마다 한 글자씩. 받는 쪽이 글자 번호로 열을 찾으므로 개수를 늘 맞춘다.
    fn labels(&self, keys: [K; 9]) -> String {
        let label = |k: K| {
            let c = self.get_char(k, false).unwrap_or(' ');
            let mut upper = c.to_uppercase();
            if upper.len() == 1 { upper.next().unwrap_or(c) } else { c }
        };
        keys.into_iter().map(label).collect()
    }
}

struct Cached {
    layout: String,
    checked: Instant,
    fingerprint: Option<String>,
    keymap: Rc<EnglishKeymap>,
}

thread_local! {
    static CACHE: RefCell<Option<Cached>> = const { RefCell::new(None) };
}

/// 자동 오타 교정이 키마다 부르는 판. 자판 폴더가 바뀌었는지는 1초에 한 번만 본다.
#[must_use]
pub fn cached_english_keymap(layout: &str) -> Rc<EnglishKeymap> {
    CACHE.with_borrow_mut(|cache| {
        let mut fingerprint = None;
        if let Some(c) = cache.as_mut().filter(|c| c.layout == layout) {
            if c.checked.elapsed() < crate::keystroke::FP_RECHECK {
                return c.keymap.clone();
            }
            let now = user_dir_fingerprint();
            if now == c.fingerprint {
                c.checked = Instant::now();
                return c.keymap.clone();
            }
            fingerprint = Some(now);
        }
        // 읽는 사이 바뀐 것은 다음 확인에서 다시 잡히도록 지문을 먼저 잰다.
        let fingerprint = fingerprint.unwrap_or_else(user_dir_fingerprint);
        let keymap = Rc::new(EnglishKeymap::for_layout(&ProfileRegistry::new(), layout));
        *cache = Some(Cached { layout: layout.to_string(), checked: Instant::now(), fingerprint, keymap: keymap.clone() });
        keymap
    })
}
