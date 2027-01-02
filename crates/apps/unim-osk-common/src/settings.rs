//! 설정 파일(`osk.json`)과, 화면 키보드 안에서 바꾸는 설정 줄.
//!
//! 엔진 설정(`config.json`)과 섞지 않는다 — 이 앱의 설정이 바뀌어도 데몬·TSF 는 할 일이 없다.
//! 설정 줄은 모두 단추로 바꾼다(고르기, 켬/끔, 이전 값 / 다음 값). 글을 치거나 끌어야 하는 항목을 두지 않아
//! 머물기나 스위치만 쓰는 사람도 스스로 바꿀 수 있다.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::core::board::{BOARDS, BoardKind, Control};
use crate::core::pointer::PointerConfig;

macro_rules! choice {
    ($(#[$m:meta])* $name:ident { $first:ident $(, $rest:ident)* }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { #[default] $first $(, $rest)* }
        impl $name {
            const ALL: &'static [Self] = &[Self::$first $(, Self::$rest)*];
        }
    };
}

choice! {
    /// 글쇠에 적을 글자.
    LabelMode { Both, Korean, English }
}
choice! { Theme { System, Light, Dark, HighContrast } }
choice! {
    /// 스위치 주사. `One` 은 저절로 넘어가고, `Two` 는 하나로 넘기고 하나로 고른다.
    SwitchMode { Off, One, Two }
}
choice! {
    /// 창 자리.
    Dock { Bottom, Top, BottomLeft, BottomRight }
}
choice! {
    /// 스위치로 쓸 글쇠(Windows·X11).
    SwitchKey { Off, Pause, ScrollLock, F12, Space }
}
choice! { Feedback { Off, Sound, Flash, Both } }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools, reason = "서로 무관한 켬/끔 설정이다")]
pub struct Settings {
    pub board: BoardKind,
    pub labels: LabelMode,
    pub scale_pct: u32,
    pub text_pct: u32,
    pub theme: Theme,
    pub reduce_motion: bool,
    pub highlight: bool,
    /// 바탕과 글쇠가 비치지 않는 정도(50~100). 글자는 늘 또렷하다.
    pub opacity_pct: u32,
    /// 실제 키보드로 누른 글쇠를 제자리에 비춘다. 숫자패드 팝업도 따른다.
    pub real_keys: bool,
    pub feedback: Feedback,
    pub dock: Dock,
    /// 끌어 옮긴 자리(물리 픽셀). 있으면 `dock` 대신 쓴다.
    pub position: Option<(i32, i32)>,

    pub on_press: bool,
    pub hold_ms: u32,
    pub debounce_ms: u32,
    pub repeat: bool,
    pub repeat_delay_ms: u32,
    pub repeat_interval_ms: u32,

    pub dwell: bool,
    pub dwell_ms: u32,
    /// 머문 채로 이어 넣기.
    pub dwell_repeat: bool,
    pub dwell_repeat_ms: u32,

    pub switch: SwitchMode,
    pub scan_ms: u32,
    pub gamepad: bool,
    pub switch_key: SwitchKey,

    pub autostart: bool,
    /// 입력 칸에 들어가면 저절로 띄우기.
    pub auto_show: bool,
}

impl SwitchKey {
    /// 화면 키보드가 스스로 보내는 글쇠와 겹치는지 보는 evdev 번호.
    #[must_use]
    pub fn evdev(self) -> Option<u16> {
        match self {
            Self::Off => None,
            Self::Pause => Some(119),
            Self::ScrollLock => Some(70),
            Self::F12 => Some(88),
            Self::Space => Some(57),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            board: BoardKind::default(),
            labels: LabelMode::default(),
            scale_pct: 100,
            text_pct: 100,
            theme: Theme::default(),
            reduce_motion: false,
            highlight: true,
            opacity_pct: 100,
            real_keys: true,
            feedback: Feedback::default(),
            dock: Dock::default(),
            position: None,
            on_press: false,
            hold_ms: 0,
            debounce_ms: 0,
            repeat: false,
            repeat_delay_ms: 600,
            repeat_interval_ms: 150,
            dwell: false,
            dwell_ms: 1000,
            dwell_repeat: false,
            dwell_repeat_ms: 1500,
            switch: SwitchMode::default(),
            scan_ms: 1500,
            gamepad: false,
            switch_key: SwitchKey::default(),
            autostart: false,
            auto_show: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Dwell,
    DwellMs,
    DwellRepeat,
    DwellRepeatMs,
    OnPress,
    HoldMs,
    DebounceMs,
    Repeat,
    RepeatDelayMs,
    RepeatIntervalMs,
    Switch,
    ScanMs,
    Gamepad,
    SwitchKey,
    Board,
    Scale,
    Labels,
    TextSize,
    Theme,
    Dock,
    ReduceMotion,
    Highlight,
    Opacity,
    RealKeys,
    Feedback,
    Autostart,
    AutoShow,
}

/// 설정 화면의 쪽. 한 쪽은 다섯 줄까지다.
#[must_use]
pub fn pages() -> Vec<Vec<Item>> {
    use Item as I;
    let mut start = vec![I::ReduceMotion, I::Autostart];
    // 입력 칸에 들어간 때는 데몬이 알려 준다(Linux). Windows 에는 그런 통로가 없다.
    if cfg!(target_os = "linux") {
        start.push(I::AutoShow);
    }
    let mut switch = vec![I::Switch, I::ScanMs, I::Gamepad];
    if switch_key_available() {
        switch.push(I::SwitchKey);
    }
    vec![
        vec![I::Board, I::Scale, I::Dock, I::Labels, I::TextSize],
        vec![I::Dwell, I::DwellMs, I::DwellRepeat, I::DwellRepeatMs, I::OnPress],
        vec![I::HoldMs, I::DebounceMs, I::Repeat, I::RepeatDelayMs, I::RepeatIntervalMs],
        switch,
        vec![I::Theme, I::Opacity, I::RealKeys, I::Highlight, I::Feedback],
        start,
    ]
}

/// 쪽 이름의 번역 열쇠. [`pages`] 와 차례가 같다.
pub const PAGE_NAMES: [&str; 6] =
    ["@page_board", "@page_dwell", "@page_press", "@page_switch", "@page_look", "@page_start"];

/// 일반 글쇠를 스위치로 쓸 수 있는 곳인가 — 전역 등록이 되는 Windows 와 X11 세션뿐이다.
#[must_use]
pub fn switch_key_available() -> bool {
    cfg!(windows) || (std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("DISPLAY").is_some())
}

/// 값 목록에서 방향대로 옮긴다. 목록에 없는 값(파일을 손으로 고침)이면 가까운 쪽부터 센다.
fn step_num(value: &mut u32, dir: i32, list: &[u32]) {
    let next = if dir > 0 {
        list.iter().find(|v| **v > *value).or(list.last())
    } else {
        list.iter().rev().find(|v| **v < *value).or(list.first())
    };
    if let Some(v) = next {
        *value = *v;
    }
}

fn step_choice<T: Copy + PartialEq>(value: &mut T, dir: i32, list: &[T]) {
    let at = list.iter().position(|v| v == value).unwrap_or(0);
    let len = list.len();
    *value = list[if dir > 0 { (at + 1) % len } else { (at + len - 1) % len }];
}

fn pick<T: Copy>(value: &mut T, n: usize, list: &[T]) {
    if let Some(v) = list.get(n) {
        *value = *v;
    }
}

const SCALE: &[u32] = &[75, 90, 100, 115, 130, 150, 175, 200, 250, 300];
const OPACITY: &[u32] = &[50, 60, 70, 80, 90, 100];
const TEXT: &[u32] = &[80, 90, 100, 115, 130, 150, 175, 200];
/// 글자 크기 100% 가 그림(`ui/cell.slint`)에 적힌 크기의 몇 배인가.
const BASE_TEXT: f32 = 0.8;
const HOLD: &[u32] = &[0, 100, 200, 300, 500, 700, 1000, 1500, 2000];
const DEBOUNCE: &[u32] = &[0, 100, 200, 300, 400, 500, 700, 1000];
const REPEAT_DELAY: &[u32] = &[300, 450, 600, 800, 1000, 1500, 2000, 3000];
const REPEAT_INTERVAL: &[u32] = &[50, 100, 150, 250, 400, 700, 1000, 2000];
const DWELL: &[u32] = &[300, 400, 500, 600, 800, 1000, 1200, 1500, 2000, 2500, 3000, 4000, 5000];
const SCAN: &[u32] = &[300, 500, 700, 1000, 1250, 1500, 2000, 2500, 3000, 4000, 5000, 7000, 10_000];

impl Item {
    /// 번역 열쇠.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Dwell => "set_dwell",
            Self::DwellMs => "set_dwell_ms",
            Self::DwellRepeat => "set_dwell_repeat",
            Self::DwellRepeatMs => "set_dwell_repeat_ms",
            Self::OnPress => "set_on_press",
            Self::HoldMs => "set_hold_ms",
            Self::DebounceMs => "set_debounce_ms",
            Self::Repeat => "set_repeat",
            Self::RepeatDelayMs => "set_repeat_delay_ms",
            Self::RepeatIntervalMs => "set_repeat_interval_ms",
            Self::Switch => "set_switch",
            Self::ScanMs => "set_scan_ms",
            Self::Gamepad => "set_gamepad",
            Self::SwitchKey => "set_switch_key",
            Self::Board => "set_board",
            Self::Scale => "set_scale",
            Self::Labels => "set_labels",
            Self::TextSize => "set_text",
            Self::Theme => "set_theme",
            Self::Dock => "set_dock",
            Self::ReduceMotion => "set_reduce_motion",
            Self::Highlight => "set_highlight",
            Self::Opacity => "set_opacity",
            Self::RealKeys => "set_real_keys",
            Self::Feedback => "set_feedback",
            Self::Autostart => "set_autostart",
            Self::AutoShow => "set_auto_show",
        }
    }
}

/// 설정 값을 보이는 법. 화면이 번역해 쓴다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// 번역 열쇠.
    Word(String),
    Percent(u32),
    /// 0 은 "끔" 으로 보인다.
    Seconds(u32),
}

fn word<T: Serialize>(prefix: &str, v: T) -> Shown {
    let name = serde_json::to_value(v).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    Shown::Word(format!("{prefix}_{name}"))
}

fn on_off(v: bool) -> Shown {
    Shown::Word(if v { "on" } else { "off" }.to_string())
}

impl Settings {
    #[must_use]
    pub fn shown(&self, item: Item) -> Shown {
        match item {
            Item::Dwell => on_off(self.dwell),
            Item::DwellMs => Shown::Seconds(self.dwell_ms),
            Item::DwellRepeat => on_off(self.dwell_repeat),
            Item::DwellRepeatMs => Shown::Seconds(self.dwell_repeat_ms),
            Item::OnPress => on_off(self.on_press),
            Item::HoldMs => Shown::Seconds(self.hold_ms),
            Item::DebounceMs => Shown::Seconds(self.debounce_ms),
            Item::Repeat => on_off(self.repeat),
            Item::RepeatDelayMs => Shown::Seconds(self.repeat_delay_ms),
            Item::RepeatIntervalMs => Shown::Seconds(self.repeat_interval_ms),
            Item::Switch => word("switch", self.switch),
            Item::ScanMs => Shown::Seconds(self.scan_ms),
            Item::Gamepad => on_off(self.gamepad),
            Item::SwitchKey => word("switch_key", self.switch_key),
            Item::Board => word("board", self.board),
            Item::Scale => Shown::Percent(self.scale_pct),
            Item::Labels => word("labels", self.labels),
            Item::TextSize => Shown::Percent(self.text_pct),
            Item::Theme => word("theme", self.theme),
            Item::Dock if self.position.is_some() => Shown::Word("dock_free".to_string()),
            Item::Dock => word("dock", self.dock),
            Item::ReduceMotion => on_off(self.reduce_motion),
            Item::Highlight => on_off(self.highlight),
            Item::Opacity => Shown::Percent(self.opacity_pct),
            Item::RealKeys => on_off(self.real_keys),
            Item::Feedback => word("feedback", self.feedback),
            Item::Autostart => on_off(self.autostart),
            Item::AutoShow => on_off(self.auto_show),
        }
    }

    /// 이 항목을 바꾸는 단추의 모양.
    #[must_use]
    pub fn control(item: Item) -> Control {
        match item {
            Item::Board => Control::Segments(BOARDS.len()),
            Item::Labels => Control::Segments(LabelMode::ALL.len()),
            Item::Switch => Control::Segments(SwitchMode::ALL.len()),
            Item::Theme => Control::Segments(Theme::ALL.len()),
            Item::Dwell
            | Item::DwellRepeat
            | Item::OnPress
            | Item::Repeat
            | Item::Gamepad
            | Item::ReduceMotion
            | Item::Highlight
            | Item::RealKeys
            | Item::Autostart
            | Item::AutoShow => Control::Switch,
            _ => Control::Stepper,
        }
    }

    /// 나란히 고르는 항목의 `n` 째 값을 고른다.
    pub fn choose(&mut self, item: Item, n: usize) {
        match item {
            Item::Board => pick(&mut self.board, n, &BOARDS),
            Item::Labels => pick(&mut self.labels, n, LabelMode::ALL),
            Item::Switch => pick(&mut self.switch, n, SwitchMode::ALL),
            Item::Theme => pick(&mut self.theme, n, Theme::ALL),
            _ => {}
        }
    }

    pub fn step(&mut self, item: Item, dir: i32) {
        match item {
            Item::Dwell => self.dwell = !self.dwell,
            Item::DwellMs => step_num(&mut self.dwell_ms, dir, DWELL),
            Item::DwellRepeat => self.dwell_repeat = !self.dwell_repeat,
            Item::DwellRepeatMs => step_num(&mut self.dwell_repeat_ms, dir, DWELL),
            Item::OnPress => self.on_press = !self.on_press,
            Item::HoldMs => step_num(&mut self.hold_ms, dir, HOLD),
            Item::DebounceMs => step_num(&mut self.debounce_ms, dir, DEBOUNCE),
            Item::Repeat => self.repeat = !self.repeat,
            Item::RepeatDelayMs => step_num(&mut self.repeat_delay_ms, dir, REPEAT_DELAY),
            Item::RepeatIntervalMs => step_num(&mut self.repeat_interval_ms, dir, REPEAT_INTERVAL),
            Item::Switch => step_choice(&mut self.switch, dir, SwitchMode::ALL),
            Item::ScanMs => step_num(&mut self.scan_ms, dir, SCAN),
            Item::Gamepad => self.gamepad = !self.gamepad,
            Item::SwitchKey => step_choice(&mut self.switch_key, dir, SwitchKey::ALL),
            Item::Board => step_choice(&mut self.board, dir, &BOARDS),
            Item::Scale => step_num(&mut self.scale_pct, dir, SCALE),
            Item::Labels => step_choice(&mut self.labels, dir, LabelMode::ALL),
            Item::TextSize => step_num(&mut self.text_pct, dir, TEXT),
            Item::Theme => step_choice(&mut self.theme, dir, Theme::ALL),
            Item::Dock => self.next_dock(dir),
            Item::ReduceMotion => self.reduce_motion = !self.reduce_motion,
            Item::Highlight => self.highlight = !self.highlight,
            Item::Opacity => step_num(&mut self.opacity_pct, dir, OPACITY),
            Item::RealKeys => self.real_keys = !self.real_keys,
            Item::Feedback => step_choice(&mut self.feedback, dir, Feedback::ALL),
            Item::Autostart => self.autostart = !self.autostart,
            Item::AutoShow => self.auto_show = !self.auto_show,
        }
    }

    /// 다음 자리로. 끌어 옮긴 자리에 있었으면 정해진 자리로 돌아온다.
    pub fn next_dock(&mut self, dir: i32) {
        if self.position.take().is_none() {
            step_choice(&mut self.dock, dir, Dock::ALL);
        }
    }

    /// 화면에 적을 글자의 배율. `system` 은 시스템의 글자 배율이다.
    #[must_use]
    pub fn text_scale(&self, system: f32) -> f32 {
        (BASE_TEXT * system * unim_num::u32_to_f32(self.text_pct) / 100.0).clamp(0.6, 1.6)
    }

    /// 고대비로 그릴 것인가. `system` 은 시스템 고대비가 켜졌는가이다.
    #[must_use]
    pub fn high_contrast(&self, system: bool) -> bool {
        self.theme == Theme::HighContrast || (self.theme == Theme::System && system)
    }

    #[must_use]
    pub fn pointer(&self) -> PointerConfig {
        PointerConfig {
            on_press: self.on_press,
            hold_ms: self.hold_ms.into(),
            debounce_ms: self.debounce_ms.into(),
            repeat: self.repeat,
            repeat_delay_ms: self.repeat_delay_ms.into(),
            repeat_interval_ms: self.repeat_interval_ms.into(),
            dwell: self.dwell,
            dwell_ms: self.dwell_ms.into(),
            dwell_again_ms: self.dwell_repeat.then_some(self.dwell_repeat_ms.into()),
        }
    }

    /// 손으로 고친 파일이 앱을 못 쓰게 만들지 않도록 범위 안으로 되돌린다.
    fn clamped(mut self) -> Self {
        for (v, list) in [
            (&mut self.scale_pct, SCALE),
            (&mut self.text_pct, TEXT),
            (&mut self.opacity_pct, OPACITY),
            (&mut self.hold_ms, HOLD),
            (&mut self.debounce_ms, DEBOUNCE),
            (&mut self.repeat_delay_ms, REPEAT_DELAY),
            (&mut self.repeat_interval_ms, REPEAT_INTERVAL),
            (&mut self.dwell_ms, DWELL),
            (&mut self.dwell_repeat_ms, DWELL),
            (&mut self.scan_ms, SCAN),
        ] {
            *v = (*v).clamp(list[0], list[list.len() - 1]);
        }
        self
    }

    /// 파일이 없으면 기본값. 읽지 못하는 파일은 `.bad` 로 옮겨 두고 기본값으로 시작한다.
    #[must_use]
    pub fn load() -> Self {
        let Some(path) = file() else {
            return Self::default();
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&text) {
            Ok(s) => s.clamped(),
            Err(e) => {
                eprintln!("[unim-osk] osk.json 을 읽지 못해 기본값으로 시작한다: {e}");
                let _ = std::fs::rename(&path, path.with_extension("json.bad"));
                Self::default()
            }
        }
    }

    /// 설정 파일에 적는다.
    ///
    /// # Errors
    /// 설정 폴더가 없거나 파일을 쓰지 못했을 때.
    pub fn save(&self) -> std::io::Result<()> {
        let path = file().ok_or_else(|| std::io::Error::other("no config directory"))?;
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        unim::atomic_io::atomic_write(&path, text + "\n")
    }
}

/// 바탕을 따로 비치게 그릴 수 없을 때 창 전체의 불투명도(%). 화면의 `Skin.key-solid` 와 같은 식이다.
#[must_use]
pub fn whole_opacity(percent: u32) -> u32 {
    100 - 100u32.saturating_sub(percent) * 47 / 100
}

fn file() -> Option<PathBuf> {
    unim::paths::config_dir().map(|d| d.join("unim").join("osk.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 모든 항목이 화면에 한 번씩 나오고, 한 쪽이 다섯 줄을 넘지 않는다.
    #[test]
    fn pages_fit_and_do_not_repeat() {
        let pages = pages();
        assert!(pages.iter().all(|p| !p.is_empty() && p.len() <= crate::core::board::SETTINGS_ROWS));
        let all = pages.concat();
        for (i, a) in all.iter().enumerate() {
            assert!(!all[i + 1..].contains(a), "{a:?}");
        }
    }

    /// 어느 항목이든 단추만으로 값이 바뀌고, 되돌릴 수 있다.
    #[test]
    fn every_item_changes_with_the_buttons() {
        for item in pages().concat() {
            // 끝 값에서는 한쪽으로 더 가지 않으므로 가운데 값에서 시작한다.
            let mut s = Settings { opacity_pct: 80, ..Default::default() };
            let before = s.shown(item);
            s.step(item, 1);
            assert_ne!(s.shown(item), before, "{item:?}");
            s.step(item, -1);
            assert_eq!(s.shown(item), before, "{item:?}");
        }
    }

    #[test]
    fn numbers_stop_at_the_ends_and_files_are_clamped() {
        let mut s = Settings { hold_ms: 2000, ..Default::default() };
        s.step(Item::HoldMs, 1);
        assert_eq!(s.hold_ms, 2000);
        let s: Settings = serde_json::from_str(r#"{"dwell_ms": 1, "scale_pct": 9999, "unknown": 3}"#).unwrap();
        let s = s.clamped();
        assert_eq!((s.dwell_ms, s.scale_pct, s.scan_ms), (300, 300, 1500));
        // 없앤 판을 골라 둔 파일도 나머지 설정을 잃지 않는다.
        let s: Settings = serde_json::from_str(r#"{"board": "keypad", "scale_pct": 130}"#).unwrap();
        assert_eq!((s.board, s.scale_pct), (BoardKind::Numpad, 130));
    }
}
