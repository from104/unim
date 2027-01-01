//! 설정에 적힌 단축키 표기를 `RegisterHotKey` 인자로 바꾼다.
//!
//! 표기는 엔진의 `InputEngine::parse_atf_hotkey`(Ctrl+Alt+F11 · Super+Shift+A …)를 그대로 쓰고,
//! `KeyCode` → VK 는 `KeyCode::from_win32_vk` 를 거꾸로 찾는다(새 표 없음).

use unim::input_engine::InputEngine;
use unim::keycode::KeyCode;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
};

/// `KeyCode` 에 대응하는 가장 낮은 VK. `from_win32_vk` 의 역함수(없으면 None).
fn vk_for(code: KeyCode) -> Option<u32> {
    (0_u16..=255).find(|&vk| KeyCode::from_win32_vk(vk) == code).map(u32::from)
}

/// 표기를 (수식키, VK) 로.
///
/// # Errors
///
/// `parse`(표기 오류) 또는 `no-vk`(대응하는 VK 없음).
pub fn parse_combo(combo: &str) -> Result<(HOT_KEY_MODIFIERS, u32), &'static str> {
    let hk = InputEngine::parse_atf_hotkey(combo).ok_or("parse")?;
    let vk = vk_for(hk.code).ok_or("no-vk")?;
    let table = [
        (hk.mods.control, MOD_CONTROL),
        (hk.mods.alt, MOD_ALT),
        (hk.mods.shift, MOD_SHIFT),
        (hk.mods.super_key, MOD_WIN),
    ];
    let mods = table.iter().filter(|(on, _)| *on).fold(MOD_NOREPEAT, |all, (_, m)| all | *m);
    Ok((mods, vk))
}
