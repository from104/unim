//! Windows 파이프 전송(`serve_pipe.rs`)의 순수 부분 — 줄 나누기·명령 매핑·ack 기다리기·레벨 솎기.
//! Win32 를 쓰지 않아 Linux 에서도 시험한다.
// Linux 에서는 시험에서만 쓰여 일부 항목이 안 쓰인 채 남는다.
#![cfg_attr(not(windows), allow(dead_code))]

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::serve::Cmd;
use crate::wire::voice_wire::action;

/// 한 줄 최대 길이(와이어 문서 §5.6 — 허브·TSF 와 같은 한도).
pub const MAX_LINE_BYTES: usize = 1 << 20;

/// 바이트 조각을 모아 `\n` 으로 끝나는 줄로 나눈다.
#[derive(Default)]
pub struct LineBuf {
    acc: Vec<u8>,
}

impl LineBuf {
    /// 조각을 넣고 완성된 줄들(개행 뺀 것, 빈 줄 제외)을 돌려준다. 개행 없이 한도를 넘으면 `Err`(연결을 끊어야 한다).
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Vec<u8>>, ()> {
        self.acc.extend_from_slice(bytes);
        let mut lines = Vec::new();
        while let Some(pos) = self.acc.iter().position(|&b| b == b'\n') {
            let mut line: Vec<u8> = self.acc.drain(..=pos).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if !line.is_empty() {
                lines.push(line);
            }
        }
        if self.acc.len() > MAX_LINE_BYTES {
            self.acc.clear();
            return Err(());
        }
        Ok(lines)
    }
}

/// `voice_cmd.action` → (상태 기계 명령, 버림 플래그를 먼저 세울지).
/// `cancel`·`interrupt` 는 Linux 의 D-Bus `Cancel` 과 같아 처리 중인 구간도 버린다.
pub fn map_action(a: &str) -> Option<(Cmd, bool)> {
    match a {
        action::TOGGLE => Some((Cmd::Toggle, false)),
        action::START => Some((Cmd::Start, false)),
        action::STOP => Some((Cmd::Stop, false)),
        action::CANCEL | action::INTERRUPT => Some((Cmd::Cancel, true)),
        _ => None,
    }
}

/// 마지막으로 받은 `commit_ack` 한 건. 커밋 스레드가 같은 `id` 를 기다린다.
#[derive(Default)]
pub struct AckSlot {
    slot: Mutex<Option<(u64, bool)>>,
    cv: Condvar,
}

impl AckSlot {
    pub fn clear(&self) {
        if let Ok(mut g) = self.slot.lock() {
            *g = None;
        }
    }

    pub fn set(&self, id: u64, committed: bool) {
        if let Ok(mut g) = self.slot.lock() {
            *g = Some((id, committed));
        }
        self.cv.notify_all();
    }

    /// `id` 의 ack 를 `timeout` 까지 기다린다. 다른 `id` 의 ack(늦게 온 옛것)는 버린다. 시간이 넘으면 `None`.
    pub fn wait(&self, id: u64, timeout: Duration) -> Option<bool> {
        let deadline = Instant::now() + timeout;
        let mut g = self.slot.lock().ok()?;
        loop {
            match *g {
                Some((i, c)) if i == id => {
                    *g = None;
                    return Some(c);
                }
                Some(_) => *g = None,
                None => {}
            }
            let left = deadline.checked_duration_since(Instant::now())?;
            g = self.cv.wait_timeout(g, left).ok()?.0;
        }
    }
}

/// 레벨 시그널을 `min` 간격 이하로 솎는다(약 10 Hz).
pub struct Throttle {
    last: Mutex<Option<Instant>>,
    min: Duration,
}

impl Throttle {
    pub fn new(min: Duration) -> Throttle {
        Throttle {
            last: Mutex::new(None),
            min,
        }
    }

    pub fn allow(&self) -> bool {
        let Ok(mut g) = self.last.lock() else {
            return false;
        };
        let now = Instant::now();
        match *g {
            Some(t) if now.duration_since(t) < self.min => false,
            _ => {
                *g = Some(now);
                true
            }
        }
    }
}

/// 전역 단축키를 받았을 때 상태 기계로 넘길지 — 넣을 칸이 없으면(`ready` 거짓) 켜기만 막는다.
/// 듣는 중·인식 중(`active`)이면 끄기라서 늘 넘긴다. 모델 읽는 중은 active 가 아니다(읽은 뒤 켜진다).
pub fn hotkey_passes(ready: bool, active: bool) -> bool {
    ready || active
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn line_buf_splits_across_chunks_and_strips_crlf() {
        let mut b = LineBuf::default();
        assert_eq!(b.push(b"{\"a\":1}\n{\"b\"").unwrap().len(), 1);
        let l = b.push(b":2}\r\n\n").unwrap();
        assert_eq!(l, vec![b"{\"b\":2}".to_vec()]);
    }

    #[test]
    fn line_buf_rejects_endless_line() {
        let mut b = LineBuf::default();
        let big = vec![b'x'; MAX_LINE_BYTES + 1];
        assert!(b.push(&big).is_err());
        assert_eq!(
            b.push(b"ok\n").unwrap(),
            vec![b"ok".to_vec()],
            "한도 오류 뒤에는 새로 시작"
        );
    }

    /// 취소·키 입력 멈춤만 버림 플래그를 먼저 세운다(D-Bus `Cancel` 과 같은 길).
    #[test]
    fn actions_map_like_dbus_methods() {
        let f = |a| map_action(a).map(|(c, flag)| (format!("{c:?}"), flag));
        assert_eq!(f("toggle"), Some(("Toggle".into(), false)));
        assert_eq!(f("start"), Some(("Start".into(), false)));
        assert_eq!(f("stop"), Some(("Stop".into(), false)));
        assert_eq!(f("cancel"), Some(("Cancel".into(), true)));
        assert_eq!(f("interrupt"), Some(("Cancel".into(), true)));
        assert_eq!(f("quit"), None, "허브가 음성을 끝낼 수는 없다");
    }

    #[test]
    fn ack_wait_matches_id_and_times_out() {
        let slot = Arc::new(AckSlot::default());
        assert_eq!(slot.wait(1, Duration::from_millis(30)), None);
        slot.set(9, true); // 옛 요청의 늦은 ack
        let s2 = slot.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            s2.set(2, false);
        });
        assert_eq!(
            slot.wait(2, Duration::from_secs(2)),
            Some(false),
            "다른 id 는 버리고 같은 id 를 기다린다"
        );
        t.join().unwrap();
        slot.set(3, true);
        assert_eq!(
            slot.wait(3, Duration::from_millis(1)),
            Some(true),
            "이미 와 있으면 바로"
        );
    }

    #[test]
    fn throttle_drops_fast_calls() {
        let t = Throttle::new(Duration::from_millis(50));
        assert!(t.allow());
        assert!(!t.allow());
        std::thread::sleep(Duration::from_millis(60));
        assert!(t.allow());
    }

    #[test]
    fn hotkey_blocks_only_start_without_target() {
        // (ready, active)
        assert!(super::hotkey_passes(true, false));
        assert!(!super::hotkey_passes(false, false));
        assert!(super::hotkey_passes(false, true));
        assert!(super::hotkey_passes(true, true));
    }
}
