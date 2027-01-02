//! 글쇠 보내기. 글자가 아니라 글쇠를 보내므로 한글 조합·자동 교정은 물리 키보드와 똑같이 돈다.
//!
//! 보안: 누른 글쇠는 로그·파일·D-Bus 어디에도 남기지 않는다. 실패는 이유만 적는다.

use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use crate::core::{KeyBurst, KeyEvent, down, up};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

const NUM_LOCK: u16 = 69;
/// 글쇠 사이 간격. 한꺼번에 밀어 넣으면 놓치는 앱이 있다.
const GAP: Duration = Duration::from_millis(2);

pub(crate) trait KeySink: Send {
    /// 글쇠 하나를 누르거나 뗀다.
    fn key(&mut self, event: KeyEvent) -> Result<(), String>;
    /// 묶음을 다 보냈다.
    fn flush(&mut self) -> Result<(), String> {
        Ok(())
    }
    /// `NumLock` 이 켜져 있는가. 알 수 없으면 `None`.
    fn num_lock(&mut self) -> Option<bool> {
        None
    }
    /// 묶음을 통째로 넘기는 통로는 간격을 스스로 둔다.
    fn paced(&self) -> bool {
        true
    }
}

/// 글쇠를 보낼 길이 있는가.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Ready,
    /// 이 환경에서는 보낼 수 없다 — 배열 보기로만 쓴다. 번역 열쇠.
    Unavailable(&'static str),
}

enum Message {
    Burst(KeyBurst),
    /// 숫자패드 글쇠. `NumLock` 이 꺼져 있으면 먼저 켠다.
    Numpad(KeyBurst),
    Quit,
}

/// 글쇠를 차례대로 보내는 스레드. 화면이 멈추지 않는다.
pub struct Injector {
    tx: mpsc::Sender<Message>,
    thread: Option<JoinHandle<()>>,
    pub route: Route,
}

impl Injector {
    /// `on_error` 는 보내는 길이 끊겼을 때 한 번 불린다(다른 스레드에서).
    pub fn start(pipe: bool, on_error: impl Fn(String) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let (sink, route) = match open(pipe) {
            Ok(s) => (Some(s), Route::Ready),
            Err(reason) => (None, Route::Unavailable(reason)),
        };
        let thread = std::thread::spawn(move || {
            let Some(mut sink) = sink else { return };
            let mut held: Vec<u16> = Vec::new();
            let mut failed = false;
            while let Ok(message) = rx.recv() {
                let (numpad, mut burst) = match message {
                    Message::Burst(b) => (false, b),
                    Message::Numpad(b) => (true, b),
                    Message::Quit => break,
                };
                if numpad && sink.num_lock() == Some(false) {
                    burst.splice(0..0, [down(NUM_LOCK), up(NUM_LOCK)]);
                }
                if let Err(e) = send(sink.as_mut(), &burst, &mut held)
                    && !std::mem::replace(&mut failed, true)
                {
                    on_error(e);
                }
            }
            release_all(sink.as_mut(), &held);
        });
        Self { tx, thread: Some(thread), route }
    }

    pub fn send(&self, burst: KeyBurst) {
        if !burst.is_empty() {
            let _ = self.tx.send(Message::Burst(burst));
        }
    }

    /// 숫자패드 글쇠를 숫자로 보낸다. 꺼져 있던 `NumLock` 은 켜진 채로 둔다 — 글쇠마다 되돌리면 조합 중인
    /// 앱이 글쇠를 하나 더 받고 표시등이 깜박인다.
    pub fn send_numpad(&self, burst: KeyBurst) {
        let _ = self.tx.send(Message::Numpad(burst));
    }

    /// 남은 묶음을 다 보내고 눌린 글쇠를 떼고 스레드를 끝낸다. 돌아온 뒤에는 프로세스가 끝나도 된다.
    pub fn finish(&mut self) {
        let _ = self.tx.send(Message::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn send(sink: &mut dyn KeySink, burst: &[KeyEvent], held: &mut Vec<u16>) -> Result<(), String> {
    for e in burst {
        sink.key(*e)?;
        held.retain(|c| *c != e.code);
        if e.down {
            held.push(e.code);
        }
        if sink.paced() {
            sink.flush()?;
            std::thread::sleep(GAP);
        }
    }
    sink.flush()
}

/// 끝날 때 눌린 채인 글쇠를 모두 뗀다. 하나가 실패해도 나머지는 뗀다.
fn release_all(sink: &mut dyn KeySink, held: &[u16]) {
    for code in held.iter().rev() {
        let _ = sink.key(up(*code));
        let _ = sink.flush();
    }
}

#[cfg(target_os = "linux")]
fn open(pipe: bool) -> Result<Box<dyn KeySink>, &'static str> {
    linux::open(pipe)
}

#[cfg(windows)]
#[allow(clippy::unnecessary_wraps, reason = "Linux 쪽과 모양을 맞춘다")]
fn open(_pipe: bool) -> Result<Box<dyn KeySink>, &'static str> {
    Ok(Box::new(windows::SendInputSink::default()))
}

#[cfg(windows)]
pub use windows::foreground_is_elevated;

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake(Vec<KeyEvent>);
    impl KeySink for Fake {
        fn key(&mut self, e: KeyEvent) -> Result<(), String> {
            self.0.push(e);
            if self.0.len() == 3 { Err("lost".into()) } else { Ok(()) }
        }
        fn paced(&self) -> bool {
            false
        }
    }

    /// 묶음을 보내다 끊겨도 무엇이 눌려 있는지 안다 — 끝날 때 뗄 수 있다.
    #[test]
    fn held_keys_are_tracked_across_a_failed_burst() {
        let (mut sink, mut held) = (Fake::default(), Vec::new());
        assert!(send(&mut sink, &[down(29), down(46), up(46), up(29)], &mut held).is_err());
        assert_eq!(held, [29, 46]);
        // 셋째에서 끊긴 통로라도 남은 것을 끝까지 떼어 본다.
        release_all(&mut sink, &held);
        assert_eq!(sink.0[3..], [up(46), up(29)]);
    }
}
