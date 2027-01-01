//! 시범 입력: 지금 고치고 있는 자판을 저장하지 않은 채 입력기 엔진으로 쳐 본다.
//!
//! 저장될 JSON 을 엔진과 같은 경로로 다시 읽어 메모리에만 얹으므로, 저장한 뒤의 동작과 같다.
//! 데몬이나 다른 앱이 하는 일(자동 오타 교정·상용구·한자)은 하지 않는다. 화면 의존이 없다.

use unim::config::{Config, InputCategory, KoreanConfig};
use unim::input_engine::InputEngine;
use unim::keycode::{KeyCode, ModifierState};
use unim::keystroke::profile::{parse_profile_str, LayoutProfile, ProfileRegistry};
use unim_keymap_common::board;
use unim_keymap_common::serializable::{to_pretty_json, validate_profile};
use unim_keymap_common::qwerty_position;

/// 메모리에만 있는 자판의 이름. 편집 중인 자판의 이름은 비어 있거나 내장과 겹칠 수 있어 쓰지 않는다.
const TRY_NAME: &str = "unim_studio_try";
/// 남겨 두는 글자 수. 넘으면 앞에서부터 버린다.
const MAX_CHARS: usize = 1000;
/// 설정에 값이 없을 때의 모아치기 창(설정 앱의 권장값과 같다).
const DEFAULT_CHORD_MS: u16 = 60;

pub struct TrySession {
    engine: InputEngine,
    config: Config,
    text: String,
}

impl TrySession {
    /// 편집 중인 자판(`EditorState::to_save_profile`)으로 시작한다. `user` 는 자판 파일에 적지 않는
    /// 취향(모아치기 창·늘여쓰기)만 빌린다. 규칙 세트와 홀로 쌍자음 풀어쓰기는 설정 앱의 선택이 아니라
    /// 자판에 적힌 대로이고, 자판에 없는 기호는 QWERTY 글자다(스튜디오가 자판을 그리는 방식과 같다).
    ///
    /// # Errors
    ///
    /// 엔진이 받지 않는 자판이면 까닭을 돌려준다(저장할 때와 같은 검사).
    pub fn new(
        profile: &LayoutProfile,
        registry: &ProfileRegistry,
        user: &KoreanConfig,
        chord: bool,
        text: String,
    ) -> Result<Self, String> {
        let mut profile = profile.clone();
        profile.name = TRY_NAME.to_string();
        validate_profile(&profile, registry)?;
        let json = to_pretty_json(&profile).map_err(|e| e.to_string())?;
        let parsed = parse_profile_str(&json).map_err(|e| e.to_string())?;
        let mut registry = registry.clone();
        registry.insert_profile(parsed);

        let mut config = Config::default();
        config.engine.auto_english.enabled = false;
        let category = if profile.language == "korean" {
            let ko = &mut config.engine.korean;
            ko.layout = TRY_NAME.to_string();
            ko.vowel_pull = user.vowel_pull.clone();
            ko.bidirectional_combine = user.bidirectional_combine;
            ko.chord_window_ms = chord.then(|| chord_ms(user).unwrap_or(DEFAULT_CHORD_MS));
            InputCategory::Korean
        } else {
            config.engine.english.layout = TRY_NAME.to_string();
            InputCategory::English
        };
        let mut engine = InputEngine::with_registry(&config, &registry);
        engine.set_input_category(category);
        engine.set_vowel_pull_retract_capable(true);
        Ok(Self { engine, config, text })
    }

    /// 글쇠 하나를 누른다. 글을 받는 앱이 하는 일(지우기·줄바꿈)까지 여기서 한다.
    pub fn press(&mut self, key: KeyCode, shift: bool) {
        let m = ModifierState { shift, ..ModifierState::default() };
        let r = self.engine.press_key(key, m, &self.config);
        for _ in 0..self.engine.take_pull_retract() {
            self.text.pop();
        }
        self.take_commit();
        if !r.consumed {
            match key {
                KeyCode::Backspace => {
                    self.text.pop();
                }
                KeyCode::Enter => self.text.push('\n'),
                _ => {}
            }
        }
        self.trim();
    }

    /// 모아치기 창이 열려 있으면 (번호, 남은 창 ms). 그만큼 지난 뒤 [`Self::chord_timeout`] 을 부른다.
    pub fn chord_pending(&self) -> Option<(u64, u16)> {
        self.engine.chord_pending_info()
    }

    /// 모아치기 창이 끝났다. 그사이 다른 글쇠가 왔으면(번호가 다르면) 아무것도 하지 않는다.
    pub fn chord_timeout(&mut self, epoch: u64) {
        if self.engine.chord_epoch_valid(epoch) {
            if let (Some(done), _) = self.engine.chord_idle_flush_pending() {
                self.text.push_str(&done);
            }
            self.trim();
        }
    }

    /// 확정된 글.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// 조합 중인 글.
    pub fn preedit(&self) -> &str {
        self.engine.preedit_str()
    }

    /// 조합을 끝내고 글을 돌려준다(자판을 고쳐 엔진을 새로 만들 때 이어 쓴다).
    pub fn finish(mut self) -> String {
        if let Some((epoch, _)) = self.chord_pending() {
            self.chord_timeout(epoch);
        }
        let preedit = self.engine.preedit_str().to_string();
        self.text + &preedit
    }

    fn take_commit(&mut self) {
        self.text.push_str(self.engine.commit_str());
        self.engine.clear_commit();
    }

    fn trim(&mut self) {
        let extra = self.text.chars().count().saturating_sub(MAX_CHARS);
        if extra > 0 {
            self.text = self.text.chars().skip(extra).collect();
        }
    }
}

/// 사용자가 켜 둔 모아치기 창. 꺼져 있거나 범위 밖이면 `None`(설정 앱의 판정과 같다).
pub fn chord_ms(user: &KoreanConfig) -> Option<u16> {
    user.chord_window_ms.filter(|ms| (10..=200).contains(ms))
}

/// 자판 그림의 글쇠 자리 → 글쇠.
pub fn key_at(row: i32, col: i32) -> Option<KeyCode> {
    let at = (u8::try_from(row).ok()?, u8::try_from(col).ok()?);
    board::ROWS
        .iter()
        .flat_map(|r| r.iter())
        .find(|k| k.ascii.and_then(qwerty_position) == Some(at))
        .map(|k| KeyCode::from_evdev_keycode(k.evdev))
}

/// 실제 글쇠 번호(evdev, Windows 글쇠판의 세트 1 번호와 같다) → 글쇠와 자판 그림의 자리.
/// 시범 입력이 받는 것은 글자키와 스페이스·백스페이스·엔터뿐이다.
pub fn key_from_scancode(code: u32) -> Option<(KeyCode, Option<(u8, u8)>)> {
    let key = board::ROWS
        .iter()
        .flat_map(|r| r.iter())
        .find(|k| u32::from(k.evdev) == code)?;
    let wanted = key.ascii.is_some() || matches!(key.special, Some("Space" | "Backspace" | "Enter"));
    wanted.then(|| (KeyCode::from_evdev_keycode(key.evdev), key.ascii.and_then(qwerty_position)))
}

/// 자판 그림의 특수키 이름 → 글쇠.
pub fn special_key(name: &str) -> Option<KeyCode> {
    match name {
        "Space" => Some(KeyCode::Space),
        "Backspace" => Some(KeyCode::Backspace),
        "Enter" => Some(KeyCode::Enter),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::EditorState;
    use unim::keystroke::profile::builtin::BUILTIN_NAMES;

    fn session(p: &LayoutProfile, chord: bool) -> TrySession {
        TrySession::new(p, &ProfileRegistry::builtin_only(), &KoreanConfig::default(), chord, String::new()).unwrap()
    }

    /// QWERTY 글자열로 친다. 대문자·위 글자는 Shift, `<` 는 백스페이스.
    fn type_keys(s: &mut TrySession, keys: &str) {
        for c in keys.chars() {
            if c == '<' {
                s.press(KeyCode::Backspace, false);
                continue;
            }
            if c == ' ' {
                s.press(KeyCode::Space, false);
                continue;
            }
            let k = board::ROWS
                .iter()
                .flat_map(|r| r.iter())
                .find(|k| k.eng_lower.starts_with(c) || k.eng_upper.starts_with(c))
                .unwrap();
            s.press(KeyCode::from_evdev_keycode(k.evdev), k.eng_upper.starts_with(c));
        }
    }

    fn shown(s: &TrySession) -> String {
        format!("{}{}", s.text(), s.preedit())
    }

    fn open(name: &str) -> EditorState {
        let reg = ProfileRegistry::builtin_only();
        EditorState::with_registry(reg.find_raw(name).unwrap(), &reg).0
    }

    #[test]
    fn unsaved_edits_are_typed() {
        let mut ed = open("ko_2bulstd");
        let mut s = session(&ed.to_save_profile(), false);
        type_keys(&mut s, "gksrmf dkssud<");
        assert_eq!((s.text(), s.preedit()), ("한글 안", "녀"));

        // k 자리를 ㅗ 로 바꾸면 저장하지 않아도 바로 그렇게 쳐진다.
        assert!(ed.set_key_label(false, 2, 7, "ㅗ".into()));
        let mut s = session(&ed.to_save_profile(), false);
        type_keys(&mut s, "gks");
        assert_eq!(shown(&s), "혼");
    }

    #[test]
    fn english_layout_types_its_own_letters() {
        let mut ed = open("en_dvorak");
        let mut s = session(&ed.to_save_profile(), false);
        type_keys(&mut s, "jdpps J<");
        assert_eq!(s.text(), "hello ");
        assert!(ed.set_key_label(false, 2, 6, "z".into()));
        let mut s = session(&ed.to_save_profile(), false);
        type_keys(&mut s, "j");
        assert_eq!(s.text(), "z");
    }

    /// 내장 자판 전부: 시범 입력과 이름으로 고른 엔진의 결과가 같다.
    #[test]
    fn every_builtin_types_like_the_engine() {
        let keys: Vec<(KeyCode, bool)> = board::ROWS
            .iter()
            .flat_map(|r| r.iter())
            .filter(|k| k.ascii.is_some())
            .flat_map(|k| [false, false, true].map(|sh| (KeyCode::from_evdev_keycode(k.evdev), sh)))
            .collect();
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        for name in BUILTIN_NAMES {
            let ed = open(name);
            let mut s = session(&ed.to_save_profile(), false);
            let mut config = Config::default();
            let korean = ed.buf.language == "korean";
            if korean {
                config.engine.korean.layout = name.to_string();
            } else {
                config.engine.english.layout = name.to_string();
            }
            let mut engine = InputEngine::with_registry(&config, &ProfileRegistry::builtin_only());
            engine.set_input_category(if korean { InputCategory::Korean } else { InputCategory::English });
            engine.set_vowel_pull_retract_capable(true);
            let mut expect = String::new();
            for _ in 0..600 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let (k, shift) = keys[usize::try_from(seed % keys.len() as u64).unwrap()];
                s.press(k, shift);
                engine.press_key(k, ModifierState { shift, ..ModifierState::default() }, &config);
                for _ in 0..engine.take_pull_retract() {
                    expect.pop();
                }
                expect.push_str(engine.commit_str());
                engine.clear_commit();
                assert_eq!(s.preedit(), engine.preedit_str(), "{name}");
            }
            assert_eq!(s.text(), expect, "{name}");
        }
    }

    #[test]
    fn chord_window_closes_on_timeout() {
        let ed = open("ko_anmatae");
        let mut s = session(&ed.to_save_profile(), true);
        type_keys(&mut s, "f");
        let (epoch, ms) = s.chord_pending().unwrap();
        assert_eq!(ms, DEFAULT_CHORD_MS);
        s.chord_timeout(epoch + 1);
        assert!(s.chord_pending().is_some(), "지난 번호는 무시한다");
        s.chord_timeout(epoch);
        assert!(s.chord_pending().is_none());
        assert_ne!(shown(&s), "");
        assert!(session(&ed.to_save_profile(), false).chord_pending().is_none());
    }

    #[test]
    fn broken_layout_is_refused_and_text_survives_rebuild() {
        let ed = open("ko_2bulstd");
        let mut s = session(&ed.to_save_profile(), false);
        type_keys(&mut s, "gks");
        let kept = s.finish();
        assert_eq!(kept, "한");
        let mut bad = ed.to_save_profile();
        bad.inherits = Some("no_such_layout".into());
        let r = TrySession::new(&bad, &ProfileRegistry::builtin_only(), &KoreanConfig::default(), false, kept);
        assert!(r.is_err());
    }

    #[test]
    fn long_text_keeps_the_tail_and_enter_breaks_lines() {
        let mut s = session(&open("en_qwerty").to_save_profile(), false);
        for _ in 0..MAX_CHARS {
            s.press(KeyCode::A, false);
        }
        s.press(KeyCode::Enter, false);
        assert_eq!(s.text().chars().count(), MAX_CHARS);
        assert!(s.text().ends_with("a\n"));
    }

    #[test]
    fn scancodes_match_board_positions() {
        assert_eq!(key_from_scancode(37), Some((KeyCode::K, Some((2, 7)))));
        assert_eq!(key_from_scancode(57), Some((KeyCode::Space, None)));
        // Tab·Shift·한/영은 창이 쓰거나 무시한다.
        assert!([15, 42, 122].iter().all(|c| key_from_scancode(*c).is_none()));
        assert_eq!(key_at(2, 7), Some(KeyCode::K));
        assert_eq!(key_at(-1, -1), None);
    }
}
