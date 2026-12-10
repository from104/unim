//! 음성 켜기·끄기 신호음. Linux 는 `unim_dbus::beep` 그대로, 그 밖의 플랫폼은 아직 소리를 내지 않는다
//! (Windows 신호음은 막대 쪽 W3 이후 — 허브가 낸다).

/// `start` 가 참이면 시작음(낮음→높음), 거짓이면 끝음. `wait_done` 이면 소리가 끝난 뒤 돌아온다.
#[cfg(unix)]
pub fn announce_voice(start: bool, wait_done: bool) {
    unim_dbus::beep::announce_voice(start, wait_done);
}

#[cfg(not(unix))]
pub fn announce_voice(_start: bool, _wait_done: bool) {}
