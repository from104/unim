//! 트레이 메뉴의 「한글 자판」·「영문 자판」·「숫자패드」·「음성 모델」 빠른 선택 목록.
//!
//! 트레이(`unim-gui-common`)와 Windows 언어 표시줄(`unim-tsf`)은 [`QuickMenuSource`] 를 직접 쓰고,
//! GNOME 확장은 데몬의 `GetQuickMenu` 가 내주는 JSON([`QuickMenu`])을 쓴다. 세 메뉴의 항목·차례·
//! 이름은 여기 한 곳에서 정한다.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use crate::atomic_io::lock_for_update;
use crate::config::{
    Config, ConfigError, ENGLISH_LAYOUT_BUILTINS, VoiceModel, english_layout_display_name, normalize_english_layout_name,
};
use crate::keystroke::category::sorted_korean_layouts;
use crate::keystroke::profile::{LayoutProfile, ProfileRegistry, user_dir_fingerprint};
use crate::keystroke::user_english_layouts;
use crate::voice_models::{InstallState, catalog_entry, engine_for_model, entries, install_state, local_models, search_dirs};

/// 다른 프로그램이 설정을 고치는 동안 기다리는 시간.
const LOCK_WAIT: Duration = Duration::from_millis(500);

/// 숫자패드로 글자 치기를 끄는 항목의 `id`. 데몬 `SetConfig` 도 이 값을 끔으로 읽는다.
const KEYPAD_OFF: &str = "off";

/// 고르는 설정의 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickKind {
    KoreanLayout,
    EnglishLayout,
    /// 숫자패드로 글자 치기: 끔 또는 키패드 자판.
    Keypad,
    VoiceModel,
}

impl QuickKind {
    pub const ALL: [Self; 4] = [Self::KoreanLayout, Self::EnglishLayout, Self::Keypad, Self::VoiceModel];

    /// 데몬 `SetConfig` 의 키.
    #[must_use]
    pub fn config_key(self) -> &'static str {
        match self {
            Self::KoreanLayout => "korean_layout",
            Self::EnglishLayout => "english_layout",
            Self::Keypad => "korean_keypad_layout",
            Self::VoiceModel => "voice_model",
        }
    }

    /// 하위 메뉴의 제목.
    #[must_use]
    pub fn title(self, korean: bool) -> &'static str {
        match (self, korean) {
            (Self::KoreanLayout, true) => "한글 자판",
            (Self::KoreanLayout, false) => "Korean Layout",
            (Self::EnglishLayout, true) => "영문 자판",
            (Self::EnglishLayout, false) => "English Layout",
            (Self::Keypad, true) => "숫자패드",
            (Self::Keypad, false) => "Numeric Keypad",
            (Self::VoiceModel, true) => "음성 모델",
            (Self::VoiceModel, false) => "Voice Model",
        }
    }
}

/// 고를 수 있는 한 항목.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QuickItem {
    /// 설정에 저장하는 값.
    pub id: String,
    pub label: String,
    /// 묶음 이름. 묶지 않는 항목은 빈 글.
    pub group: &'static str,
}

/// 하위 메뉴 하나. 항목이 없으면 메뉴에 내지 않는다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct QuickSection {
    pub title: &'static str,
    /// 지금 쓰는 항목의 `id`. `items` 가 비어 있지 않으면 그 안에 꼭 있다.
    pub current: String,
    pub items: Vec<QuickItem>,
}

impl QuickSection {
    /// 하위 메뉴의 이름: `제목: 지금 쓰는 항목`.
    #[must_use]
    pub fn heading(&self) -> String {
        match self.items.iter().find(|i| i.id == self.current) {
            Some(i) => format!("{}: {}", self.title, i.label),
            None => self.title.to_string(),
        }
    }

    /// 이어진 같은 묶음끼리 나눈다. 묶음 없는 항목은 이름이 빈 묶음이 된다.
    #[must_use]
    pub fn groups(&self) -> Vec<(&'static str, &[QuickItem])> {
        self.items.chunk_by(|a, b| a.group == b.group).map(|c| (c[0].group, c)).collect()
    }
}

/// 빠른 선택 전체.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct QuickMenu {
    pub korean_layout: QuickSection,
    pub english_layout: QuickSection,
    pub korean_keypad_layout: QuickSection,
    pub voice_model: QuickSection,
}

impl QuickMenu {
    #[must_use]
    pub fn section(&self, kind: QuickKind) -> &QuickSection {
        match kind {
            QuickKind::KoreanLayout => &self.korean_layout,
            QuickKind::EnglishLayout => &self.english_layout,
            QuickKind::Keypad => &self.korean_keypad_layout,
            QuickKind::VoiceModel => &self.voice_model,
        }
    }
}

/// 고른 항목을 설정에 넣는다. 데몬 `SetConfig` 와 같은 규칙이다(자판별 규칙 세트 보존, 모델에 엔진 맞춤).
/// 받을 수 없는 값이면 `false` 이고 설정은 그대로다.
#[must_use]
pub fn apply(config: &mut Config, kind: QuickKind, id: &str) -> bool {
    if id.trim().is_empty() {
        return false;
    }
    match kind {
        QuickKind::KoreanLayout => config.engine.korean.switch_layout(id, None),
        QuickKind::EnglishLayout => config.engine.english.layout = normalize_english_layout_name(id),
        QuickKind::Keypad => config.engine.set_keypad_layout(if id == KEYPAD_OFF { "" } else { id }),
        QuickKind::VoiceModel => {
            let Some(model) = VoiceModel::parse(id) else { return false };
            config.engine.voice.engine = engine_for_model(config.engine.voice.engine, &model);
            config.engine.voice.model = model;
        }
    }
    true
}

/// 설정 파일을 읽어 고른 항목을 넣고 저장한다(데몬이 없는 Windows 용).
///
/// 깨졌거나 읽지 못한 파일은 건드리지 않는다. 메뉴에서 자판 하나를 고른 일로 나머지 설정이 기본값이
/// 되면 안 된다(복구와 안내는 설정 앱의 일이다).
///
/// # Errors
///
/// 설정 파일을 읽거나 쓰지 못하면, 또는 값이 틀리면 `ConfigError` 를 돌려준다.
pub fn save_choice(kind: QuickKind, id: &str) -> Result<(), ConfigError> {
    let path = Config::default_config_path().ok_or_else(|| ConfigError::IoError("no config folder".into()))?;
    save_choice_to(&path, kind, id)
}

fn save_choice_to(path: &Path, kind: QuickKind, id: &str) -> Result<(), ConfigError> {
    let _lock = lock_for_update(path, LOCK_WAIT).map_err(|e| ConfigError::IoError(e.to_string()))?;
    let mut config = match Config::load_from_path(path) {
        Err(ConfigError::NotFound(_)) => Config::default(),
        read => read?,
    };
    if !apply(&mut config, kind, id) {
        return Err(ConfigError::ParseError(format!("{}: {id}", kind.config_key())));
    }
    // Windows 에서는 다른 앱의 입력기가 파일을 읽는 순간 바꿔치기가 거절되므로 몇 번 더 해 본다.
    let retries = if cfg!(windows) { 4 } else { 0 };
    for _ in 0..retries {
        if config.save_to_path(path).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    config.save_to_path(path)
}

/// 목록을 만들고, 바뀐 것만 다시 읽는다. 자판 파일은 수십 개라 폴더가 바뀔 때만 읽는다.
#[derive(Debug)]
pub struct QuickMenuSource {
    korean_ui: bool,
    config: Config,
    config_seen: Option<SystemTime>,
    /// 자판 폴더의 지문(폴더가 없으면 `None`).
    layouts_seen: Option<String>,
    layouts_read: bool,
    korean: Vec<QuickItem>,
    english: Vec<QuickItem>,
    keypad: Vec<QuickItem>,
}

impl QuickMenuSource {
    /// `korean_ui` 는 이름을 한국어로 보일지.
    #[must_use]
    pub fn new(korean_ui: bool) -> Self {
        Self {
            korean_ui,
            config: Config::default(),
            config_seen: None,
            layouts_seen: None,
            layouts_read: false,
            korean: Vec::new(),
            english: Vec::new(),
            keypad: Vec::new(),
        }
    }

    /// 지금 상태의 목록.
    pub fn load(&mut self) -> QuickMenu {
        self.load_from(Config::default_config_path().as_deref(), &search_dirs(), user_dir_fingerprint(), ProfileRegistry::new)
    }

    fn load_from(
        &mut self,
        config_path: Option<&Path>,
        model_dirs: &[PathBuf],
        layouts: Option<String>,
        registry: impl Fn() -> ProfileRegistry,
    ) -> QuickMenu {
        // 읽기만 한다. 쓰는 도중이거나 깨진 파일이면 앞서 읽은 값을 그대로 쓰고 다음에 다시 읽는다.
        let mtime = config_path.and_then(|p| std::fs::metadata(p).ok()?.modified().ok());
        if let Some(path) = config_path
            && (mtime != self.config_seen || mtime.is_none())
        {
            match Config::load_from_path(path) {
                Ok(c) => {
                    self.config = c;
                    self.config_seen = mtime;
                }
                Err(ConfigError::NotFound(_)) => {
                    self.config = Config::default();
                    self.config_seen = None;
                }
                Err(_) => {}
            }
        }
        if !self.layouts_read || self.layouts_seen != layouts {
            let reg = registry();
            self.korean = korean_items(&reg, self.korean_ui);
            self.english = english_items(&reg, self.korean_ui);
            self.keypad = keypad_items(&reg, self.korean_ui);
            self.layouts_seen = layouts;
            self.layouts_read = true;
        }
        let engine = &self.config.engine;
        QuickMenu {
            korean_layout: self.section(
                QuickKind::KoreanLayout,
                engine.korean.effective_layout_name(),
                self.korean.clone(),
            ),
            english_layout: self.section(
                QuickKind::EnglishLayout,
                normalize_english_layout_name(&engine.english.layout),
                self.english.clone(),
            ),
            korean_keypad_layout: self.section(
                QuickKind::Keypad,
                Some(engine.keypad_layout()).filter(|n| !n.is_empty()).unwrap_or(KEYPAD_OFF).to_string(),
                self.keypad.clone(),
            ),
            voice_model: self.voice_section(&engine.voice.model, model_dirs),
        }
    }

    /// 지금 쓰는 항목이 목록에 없으면(자판 파일을 지웠거나 깨짐) 맨 앞에 남겨 둔다.
    fn section(&self, kind: QuickKind, current: String, mut items: Vec<QuickItem>) -> QuickSection {
        if !current.is_empty() && !items.iter().any(|i| i.id == current) {
            items.insert(0, QuickItem { label: current.clone(), id: current.clone(), group: "" });
        }
        QuickSection { title: kind.title(self.korean_ui), current, items }
    }

    /// 받아 둔 모델만 낸다. 받기는 동의 창이 있는 설정 앱의 일이다. 받은 모델이 없으면 비운다.
    fn voice_section(&self, current: &VoiceModel, dirs: &[PathBuf]) -> QuickSection {
        let item = |m: &VoiceModel, label: String| QuickItem { id: m.as_str().to_string(), label, group: "" };
        let mut items: Vec<QuickItem> = entries()
            .map(|e| (VoiceModel::catalog(e.id), e.title))
            .filter(|(m, _)| matches!(install_state(m, dirs), InstallState::InUserDir(_) | InstallState::InSystemDir(_)))
            .map(|(m, title)| item(&m, title.to_string()))
            .collect();
        items.extend(local_models(dirs).iter().map(|(m, _)| item(m, voice_label(m))));
        if items.is_empty() {
            return QuickSection::default();
        }
        let ko = self.korean_ui;
        items.insert(0, item(&VoiceModel::Auto, if ko { "자동" } else { "Automatic" }.to_string()));
        if !items.iter().any(|i| i.id == current.as_str()) {
            let missing = if ko { "받지 않음" } else { "not downloaded" };
            items.push(item(current, format!("{} ({missing})", voice_label(current))));
        }
        QuickSection { title: QuickKind::VoiceModel.title(ko), current: current.as_str().to_string(), items }
    }
}

fn voice_label(m: &VoiceModel) -> String {
    catalog_entry(m).map_or_else(|| m.local_file().unwrap_or(m.as_str()).to_string(), |e| e.title.to_string())
}

fn korean_items(reg: &ProfileRegistry, ko: bool) -> Vec<QuickItem> {
    let mut items: Vec<QuickItem> = sorted_korean_layouts(reg, |p, name| layout_label(p, name, ko))
        .into_iter()
        .map(|l| QuickItem { id: l.name, label: l.label, group: l.category.title(ko) })
        .collect();
    tell_apart(&mut items);
    items
}

fn english_items(reg: &ProfileRegistry, ko: bool) -> Vec<QuickItem> {
    let builtin = ENGLISH_LAYOUT_BUILTINS.iter().map(|n| ((*n).to_string(), english_layout_display_name(n).to_string()));
    let user = user_english_layouts(reg).into_iter().map(|p| {
        let label = layout_label(&p, &p.name, ko);
        (p.name, label)
    });
    let mut items: Vec<QuickItem> = builtin.chain(user).map(|(id, label)| QuickItem { id, label, group: "" }).collect();
    tell_apart(&mut items);
    items
}

fn keypad_items(reg: &ProfileRegistry, ko: bool) -> Vec<QuickItem> {
    let off = QuickItem { id: KEYPAD_OFF.to_string(), label: if ko { "끔" } else { "Off" }.to_string(), group: "" };
    let layouts = reg.keypad_names().into_iter().filter_map(|n| {
        let label = reg.find_keypad(&n)?.display_name(if ko { "ko" } else { "en" });
        Some(QuickItem { id: n, label, group: "" })
    });
    let mut items: Vec<QuickItem> = std::iter::once(off).chain(layouts).collect();
    tell_apart(&mut items);
    items
}

fn layout_label(p: &LayoutProfile, name: &str, ko: bool) -> String {
    let shown = p.metadata.display_name.as_ref().map(|d| d.resolve(if ko { "ko" } else { "en" }).trim());
    shown.filter(|d| !d.is_empty()).unwrap_or(name).to_string()
}

/// 보이는 이름이 같은 항목들에는 정규 이름을 덧붙인다.
fn tell_apart(items: &mut [QuickItem]) {
    let labels: Vec<String> = items.iter().map(|i| i.label.clone()).collect();
    for i in items {
        if i.label != i.id && labels.iter().filter(|l| **l == i.label).count() > 1 {
            i.label = format!("{} ({})", i.label, i.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_follow_files_and_config() {
        let dir = std::env::temp_dir().join(format!("unim-quick-{}", std::process::id()));
        let (layouts, models) = (dir.join("layouts"), vec![dir.join("models")]);
        std::fs::create_dir_all(&layouts).unwrap();
        std::fs::create_dir_all(&models[0]).unwrap();
        let conf = dir.join("config.json");
        let reg = || ProfileRegistry::with_user_dir(layouts.clone());
        let mut src = QuickMenuSource::new(true);

        // 설정도 모델도 없다: 기본 자판이 골라져 있고 음성 모델은 비어 있다.
        let m = src.load_from(Some(&conf), &models, None, reg);
        assert_eq!(m.korean_layout.heading(), "한글 자판: 두벌식 표준");
        assert_eq!(m.english_layout.heading(), "영문 자판: QWERTY");
        assert_eq!(m.korean_keypad_layout.heading(), "숫자패드: 끔");
        assert_eq!(m.voice_model.items.len(), 0);
        let titles: Vec<_> = m.korean_layout.groups().iter().map(|g| g.0).collect();
        assert_eq!(titles, ["두벌식", "세벌식", "세벌식 갈마들이", "세벌식 모아치기"]);

        // 보이는 이름이 같은 사용자 자판은 정규 이름으로 가른다. 폴더가 바뀐 줄 모르면 다시 읽지 않는다.
        let json = crate::keystroke::get_keymap_json("ko_3bul390").replacen("\"name\": \"3bul390\"", "\"name\": \"my390\"", 1);
        std::fs::write(layouts.join("my390.json"), json).unwrap();
        assert_eq!(src.load_from(Some(&conf), &models, None, reg), m);
        std::fs::write(models[0].join("mine.gguf"), b"x").unwrap();
        let mut c = Config::default();
        assert!(apply(&mut c, QuickKind::KoreanLayout, "my390"));
        assert!(apply(&mut c, QuickKind::EnglishLayout, "gone"));
        assert!(apply(&mut c, QuickKind::VoiceModel, "qwen3-asr-0.6b"));
        assert!(!apply(&mut c, QuickKind::VoiceModel, "no such model"));
        c.save_to_path(&conf).unwrap();
        let m = src.load_from(Some(&conf), &models, Some("1".into()), reg);
        assert_eq!(m.korean_layout.current, "my390");
        assert!(m.korean_layout.heading().ends_with("(my390)"), "{}", m.korean_layout.heading());
        assert_eq!(m.english_layout.items[0].id, "gone");
        let voice: Vec<_> = m.voice_model.items.iter().map(|i| (i.id.as_str(), i.label.as_str())).collect();
        assert_eq!(
            voice,
            [("auto", "자동"), ("local:mine.gguf", "mine.gguf"), ("qwen3-asr-0.6b", "Qwen3-ASR 0.6B (받지 않음)")]
        );

        // 숫자패드는 꺼도 고른 자판이 남아, 단축키로 켜면 그 자판으로 돌아온다.
        let mut pad = Config::default();
        assert!(apply(&mut pad, QuickKind::Keypad, "ko_pad_sky") && apply(&mut pad, QuickKind::Keypad, KEYPAD_OFF));
        assert_eq!(pad.engine.keypad_layout(), "");
        assert!(pad.engine.toggle_keypad());
        assert_eq!(pad.engine.keypad_layout(), "ko_pad_sky");

        // 고른 것만 바뀌고, 깨진 설정 파일은 읽을 때도 고를 때도 그대로 둔다.
        save_choice_to(&conf, QuickKind::EnglishLayout, "dvorak").unwrap();
        let saved = Config::load_from_path(&conf).unwrap();
        assert_eq!((saved.engine.english.layout.as_str(), saved.engine.korean.effective_layout_name()), ("dvorak", c.engine.korean.effective_layout_name()));
        c.save_to_path(&conf).unwrap();
        let m = src.load_from(Some(&conf), &models, Some("1".into()), reg);
        std::fs::write(&conf, "{").unwrap();
        assert!(save_choice_to(&conf, QuickKind::EnglishLayout, "dvorak").is_err());
        assert_eq!(std::fs::read(&conf).unwrap(), b"{");
        assert_eq!(src.load_from(Some(&conf), &models, Some("1".into()), reg), m);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
