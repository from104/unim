//! 앱에 차례로 보내야 하는 일(글자 지우기 → 확정 → 키 전달)을 하나씩 잇는 체인.
//!
//! 지우는 `BackSpace` 와 확정 뒤에 넘길 키는 XIM `ForwardEvent` 로 앱에 직접 보낸다. 예전에는
//! `XTestFakeKeyEvent` 로 주입했는데, GNOME Wayland 의 Xwayland 는 `XTest` 를 원격 데스크톱
//! 포털로 넘겨 "원격 상호 작용" 허용 창을 띄우고, 허용할 때까지 키를 붙잡아 둔다.
//!
//! 한 번에 하나만 보내고 앱의 `XIM_SYNC_REPLY` 를 기다린다. libX11 은 IM 이 보낸 이벤트를 자기
//! 큐 **앞**에 끼우고(`XPutBackEvent`) "IM 이 보낸 이벤트" 표시를 IM 단위 단일 플래그로 관리한다.
//! 그래서 둘을 겹쳐 보내면 순서가 뒤집히고 둘째는 새 키로 되돌아온다. 동기 플래그를 세운
//! `ForwardEvent`·`Commit` 의 응답은 앱이 그 이벤트를 큐에서 꺼낼 때(`imDefFlt.c`
//! `_XimPendingFilter`) 나온다. xcb-imdkit 과 xim-rs 는 콜백을 부른 직후 응답한다.

use std::time::{Duration, Instant};

use super::{
    fresh_backspace_keycode, unim_log, Connection, DbusRequest, HasConnection, KeyPressEvent, Ordering, Server, ServerError,
    ServerHandler, UnimHandler, UnimInputContext, UserInputContext, X11rbServer, XimConnections,
};

/// X11 `KeyPress` 이벤트 번호.
const KEY_PRESS: u8 = 2;

/// 앱이 응답할 일.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Delete,
    Commit,
    Key,
}

/// 커서 앞 글 교체 한 건(오타 교정·한자 교체·상용구·모음 끌어오기).
pub(super) struct Replacement {
    pub(super) delete_chars: u32,
    pub(super) commit_text: String,
    pub(super) preedit_text: String,
}

/// 진행 중인 체인. 있는 동안 같은 IC 의 사용자 키는 `held_keys` 에 보류한다.
pub(super) struct Chain {
    context_path: String,
    /// 마지막으로 앱에 보낸 시각.
    sent_at: Instant,
    waiting: Step,
    deletes_left: u32,
    /// 다 지운 뒤 넣을 글.
    commit: Option<String>,
    /// 확정 뒤에 그릴 조합. 비어 있으면 엔진을 비운다. 교체 체인에만 있다.
    preedit: Option<String>,
    /// 확정 뒤에 앱으로 넘길 키(조합 중 Enter 등).
    key: Option<KeyPressEvent>,
    /// 마지막으로 보낸 뒤에 온 응답을 버린 체인의 것으로 보고 넘겼다. 더 오지 않으면 그것이 이 체인의
    /// 응답이었다.
    reply_skipped: bool,
}

impl Chain {
    fn new(context_path: &str, waiting: Step) -> Self {
        Self {
            context_path: context_path.to_string(),
            sent_at: Instant::now(),
            waiting,
            deletes_left: 0,
            commit: None,
            preedit: None,
            key: None,
            reply_skipped: false,
        }
    }
}

/// X11 키 이벤트를 XIM 전송 형식으로 옮긴다.
fn to_wire(xev: &KeyPressEvent) -> xim::XEvent {
    xim::XEvent {
        response_type: xev.response_type,
        detail: xev.detail,
        sequence: xev.sequence,
        time: xev.time,
        root: xev.root,
        event: xev.event,
        child: xev.child,
        root_x: xev.root_x,
        root_y: xev.root_y,
        event_x: xev.event_x,
        event_y: xev.event_y,
        state: xev.state.into(),
        same_screen: xev.same_screen,
    }
}

/// 직전 키 이벤트를 본떠 수식키 없는 `BackSpace` 누름을 만든다. 창 필드가 앱이 받던 것과 같아야
/// libX11 의 필터가 IM 이 보낸 이벤트로 알아본다.
fn backspace_from(template: &KeyPressEvent, keycode: u8) -> KeyPressEvent {
    KeyPressEvent {
        response_type: KEY_PRESS,
        detail: keycode,
        state: 0u16.into(),
        ..*template
    }
}

impl UnimHandler {
    /// 앱이 이 시간 안에 응답하지 않으면 기다리지 않는다. 잠깐 멈춘 앱에 키를 겹쳐 보내면 순서가
    /// 뒤집히므로(모듈 문서) 넉넉히 둔다.
    const CHAIN_STALL: Duration = Duration::from_secs(4);

    /// 넘긴 응답이 이 체인의 것이었다고 보기까지 기다리는 시간.
    const SKIPPED_REPLY_WAIT: Duration = Duration::from_millis(300);

    /// 버린 체인의 늦은 응답을 무시하는 유효 시간.
    const STALE_REPLY_TTL: Duration = Duration::from_secs(10);

    /// 교체를 시작한다. 다른 체인이 진행 중이면 그 뒤에 잇는다.
    pub(super) fn start_replacement<C: Connection + HasConnection>(
        &mut self,
        server: &mut X11rbServer<C>,
        user_ic: &mut UserInputContext<UnimInputContext>,
        replacement: Replacement,
    ) -> Result<(), ServerError> {
        self.drop_chain_of_others(&user_ic.user_data.context_path);
        if self.chain.is_some() {
            self.queued_replacements.push_back(replacement);
            return Ok(());
        }
        let mut chain = Chain::new(&user_ic.user_data.context_path, Step::Delete);
        chain.deletes_left = replacement.delete_chars;
        chain.commit = Some(replacement.commit_text).filter(|t| !t.is_empty());
        chain.preedit = Some(replacement.preedit_text);
        self.advance_chain(server, user_ic, chain)
    }

    /// 확정 글을 보내고, 앱이 받은 뒤 `key` 를 넘긴다. `key` 가 없으면 순서만 지킨다.
    pub(super) fn commit_in_chain<C: Connection + HasConnection>(
        &mut self,
        server: &mut X11rbServer<C>,
        user_ic: &mut UserInputContext<UnimInputContext>,
        text: &str,
        key: Option<KeyPressEvent>,
    ) -> Result<(), ServerError> {
        let mut chain = Chain::new(&user_ic.user_data.context_path, Step::Commit);
        chain.commit = Some(text.to_string());
        chain.key = key;
        self.advance_chain(server, user_ic, chain)
    }

    /// 다음 할 일 하나를 앱에 보낸다. 남은 일이 없으면 체인을 끝낸다.
    fn advance_chain<C: Connection + HasConnection>(
        &mut self,
        server: &mut X11rbServer<C>,
        user_ic: &mut UserInputContext<UnimInputContext>,
        mut chain: Chain,
    ) -> Result<(), ServerError> {
        chain.sent_at = Instant::now();
        chain.reply_skipped = false;

        if chain.deletes_left > 0 {
            let keycode = unsafe { fresh_backspace_keycode(self.display) };
            let Some(template) = user_ic.user_data.last_key.filter(|_| keycode != 0) else {
                unim_log!("XIM_HANDLER", "교체 포기: BackSpace 를 만들 수 없음 (키코드={})", keycode);
                let _ = self.dbus_tx.blocking_send(DbusRequest::Reset {
                    context_path: chain.context_path,
                });
                return self.finish_chain(server, user_ic);
            };
            chain.deletes_left -= 1;
            chain.waiting = Step::Delete;
            self.chain = Some(chain);
            let sent = forward_key_sync(server, user_ic, &backspace_from(&template, keycode));
            return self.abandon_on_error(sent);
        }

        if let Some(text) = chain.commit.take() {
            unim_log!("XIM_HANDLER", "체인 확정 {}자", text.chars().count());
            chain.waiting = Step::Commit;
            self.chain = Some(chain);
            self.mark_spot_update_expected();
            let sent = commit_sync(server, user_ic, &text);
            return self.abandon_on_error(sent);
        }

        if let Some(preedit) = chain.preedit.take() {
            if preedit.is_empty() {
                // 조합 없이 끝나는 교체는 엔진을 비운다. 보류 키는 이 Reset 뒤에 처리된다
                // (같은 DBus 큐로 직렬 처리).
                let _ = self.dbus_tx.blocking_send(DbusRequest::Reset {
                    context_path: chain.context_path.clone(),
                });
                if !user_ic.user_data.preedit_cache.is_empty() {
                    self.clear_preedit(server, user_ic)?;
                }
            } else {
                self.preedit(server, user_ic, &preedit)?;
                server.conn().flush().ok();
            }
        }

        if let Some(key) = chain.key.take() {
            chain.waiting = Step::Key;
            self.chain = Some(chain);
            let sent = forward_key_sync(server, user_ic, &key);
            return self.abandon_on_error(sent);
        }

        self.finish_chain(server, user_ic)
    }

    /// 보내지 못했으면 응답도 오지 않으므로 체인과 보류 키를 버린다.
    fn abandon_on_error(&mut self, sent: Result<(), ServerError>) -> Result<(), ServerError> {
        if sent.is_err() {
            self.chain = None;
            self.drop_chain();
        }
        sent
    }

    /// 체인을 끝내고, 밀린 교체와 보류한 키를 이어서 처리한다.
    fn finish_chain<C: Connection + HasConnection>(
        &mut self,
        server: &mut X11rbServer<C>,
        user_ic: &mut UserInputContext<UnimInputContext>,
    ) -> Result<(), ServerError> {
        self.chain = None;
        self.mark_spot_update_expected();
        if let Some(next) = self.queued_replacements.pop_front() {
            return self.start_replacement(server, user_ic, next);
        }
        self.redispatch_held_keys(server, user_ic)
    }

    /// 보류 키를 친 순서대로 핸들러에 다시 넣는다. 앱에 무언가를 보낸 키가 있으면 그 응답을 받은 뒤
    /// 나머지를 잇는다.
    fn redispatch_held_keys<C: Connection + HasConnection>(
        &mut self,
        server: &mut X11rbServer<C>,
        user_ic: &mut UserInputContext<UnimInputContext>,
    ) -> Result<(), ServerError> {
        while let Some(xev) = self.held_keys.pop_front() {
            self.redispatching = true;
            let consumed = <Self as ServerHandler<X11rbServer<C>>>::handle_forward_event(self, server, user_ic, &xev);
            self.redispatching = false;
            let consumed = consumed.inspect_err(|_| self.drop_chain())?;
            if !consumed {
                let mut chain = Chain::new(&user_ic.user_data.context_path, Step::Key);
                chain.key = Some(xev);
                return self.advance_chain(server, user_ic, chain);
            }
            if self.chain.is_some() {
                return Ok(());
            }
            // 이 키가 새 교체를 냈으면(시그널은 응답과 다른 태스크로 온다) 나머지는 그 뒤에 처리한다.
            if !self.held_keys.is_empty() && Self::replacement_signal_arrives() {
                self.held_since = Some((Instant::now(), user_ic.user_data.context_path.clone()));
                return Ok(());
            }
        }
        self.held_since = None;
        Ok(())
    }

    /// 교체 시그널이 큐에 있거나 곧 들어오는가(최대 5ms 기다림).
    fn replacement_signal_arrives() -> bool {
        use crate::dbus_client::AUTOFIX_SIGNALS_QUEUED;
        for _ in 0..5 {
            if AUTOFIX_SIGNALS_QUEUED.load(Ordering::SeqCst) > 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        AUTOFIX_SIGNALS_QUEUED.load(Ordering::SeqCst) > 0
    }

    /// 이 IC 의 키를 지금 보류해야 하는가.
    pub(super) fn holds_keys_of(&self, context_path: &str) -> bool {
        !self.redispatching
            && (self.chain.as_ref().is_some_and(|c| c.context_path == context_path)
                || self.held_since.as_ref().is_some_and(|(_, p)| p == context_path))
    }

    /// 교체가 글을 지우거나 넣는 중인가. 이때 오는 스팟 보고는 사용자 클릭이 아니다.
    pub(super) fn chain_active(&self, context_path: &str) -> bool {
        self.chain.as_ref().is_some_and(|c| c.context_path == context_path)
    }

    /// 앱이 직전에 보낸 것을 처리했다.
    pub(super) fn on_sync_reply<C: Connection + HasConnection>(
        &mut self,
        server: &mut X11rbServer<C>,
        user_ic: &mut UserInputContext<UnimInputContext>,
    ) -> Result<(), ServerError> {
        let path = &user_ic.user_data.context_path;
        if let Some(i) = self.stale_replies.iter().position(|(at, p)| p == path && at.elapsed() < Self::STALE_REPLY_TTL) {
            self.stale_replies.remove(i);
            if let Some(chain) = self.chain.as_mut().filter(|c| c.context_path == *path) {
                chain.reply_skipped = true;
                chain.sent_at = Instant::now();
            }
            return Ok(());
        }
        match self.chain.take_if(|c| c.context_path == *path) {
            Some(chain) => self.advance_chain(server, user_ic, chain),
            None => Ok(()),
        }
    }

    /// 응답하지 않는 앱을 더 기다리지 않는다. 지우는 중이면 교체를 포기하고(반쯤 지운 자리에 글을 넣지
    /// 않는다), 확정이나 키를 보낸 뒤면 앱이 받은 것으로 보고 나머지를 잇는다.
    pub fn check_chain_stall<C: Connection + HasConnection>(
        &mut self,
        server: &mut X11rbServer<C>,
        connections: &mut XimConnections<UnimInputContext>,
    ) {
        if let Some(chain) = self
            .chain
            .take_if(|c| c.reply_skipped && c.sent_at.elapsed() > Self::SKIPPED_REPLY_WAIT)
        {
            // 늦은 응답을 기다린 앱이 그 응답을 보내지 않았다. 넘긴 응답을 이 체인의 것으로 본다.
            let path = chain.context_path.clone();
            if let Some(user_ic) = connections.input_contexts_mut().find(|u| u.user_data.context_path == path) {
                if let Err(err) = self.advance_chain(server, user_ic, chain) {
                    unim_log!("XIM_HANDLER", "체인 잇기 실패: {:?}", err);
                }
                server.conn().flush().ok();
            } else {
                self.drop_chain();
            }
            return;
        }
        let (path, deleting) = match (&self.chain, &self.held_since) {
            (Some(c), _) if c.sent_at.elapsed() > Self::CHAIN_STALL => (c.context_path.clone(), c.waiting == Step::Delete),
            (None, Some((at, path))) if at.elapsed() > Self::CHAIN_STALL => (path.clone(), false),
            _ => return,
        };
        unim_log!("XIM_HANDLER", "체인 응답 없음 (지우는 중={})", deleting);
        let Some(user_ic) = connections.input_contexts_mut().find(|u| u.user_data.context_path == path) else {
            self.drop_chain();
            return;
        };
        if deleting {
            self.drop_chain();
            let _ = self.dbus_tx.blocking_send(DbusRequest::Reset { context_path: path });
            return;
        }
        let result = if let Some(chain) = self.chain.take() {
            self.expect_stale_reply(path);
            self.advance_chain(server, user_ic, chain)
        } else {
            self.redispatch_held_keys(server, user_ic)
        };
        if let Err(err) = result {
            unim_log!("XIM_HANDLER", "체인 잇기 실패: {:?}", err);
        }
        server.conn().flush().ok();
    }

    fn expect_stale_reply(&mut self, context_path: String) {
        self.stale_replies.retain(|(at, _)| at.elapsed() < Self::STALE_REPLY_TTL);
        self.stale_replies.push((Instant::now(), context_path));
    }

    /// 다른 IC 로 입력이 옮겨 갔다. 그 전 IC 의 체인·보류 키가 새 IC 로 새지 않게 버린다.
    /// `UnsetIcFocus` 를 보내지 않는 앱이 있다.
    pub(super) fn drop_chain_of_others(&mut self, context_path: &str) {
        let other = self
            .chain
            .as_ref()
            .map(|c| &c.context_path)
            .or(self.held_since.as_ref().map(|(_, p)| p))
            .filter(|p| *p != context_path)
            .cloned();
        if let Some(other) = other {
            unim_log!("XIM_HANDLER", "다른 IC 로 옮김: 체인 버림");
            self.drop_chain();
            let _ = self.dbus_tx.blocking_send(DbusRequest::Reset { context_path: other });
        }
    }

    /// 체인을 버린다. 이미 보낸 것의 늦은 응답은 무시하고 보류 키와 밀린 교체도 버린다. 엔진 Reset 은
    /// 부른 쪽이 한다.
    pub(super) fn drop_chain(&mut self) {
        if let Some(chain) = self.chain.take() {
            self.expect_stale_reply(chain.context_path);
        }
        self.queued_replacements.clear();
        self.held_since = None;
        if !self.held_keys.is_empty() {
            unim_log!("XIM_HANDLER", "체인 버림 — 보류 키 {}개도 버림", self.held_keys.len());
            self.held_keys.clear();
        }
    }

    /// IC 가 포커스를 잃거나 파괴될 때, 그 IC 의 체인을 버린다.
    pub(super) fn drop_chain_of(&mut self, context_path: &str) {
        if self.holds_keys_of(context_path) {
            unim_log!("XIM_HANDLER", "포커스 이탈·IC 삭제: 체인 버림");
            self.drop_chain();
        }
    }

    /// 앱이 IC 를 리셋했다. 지우는 중이면 교체를 버린다. 확정이나 키 전달을 기다리는 중이면 앱이 그
    /// 글을 받아 처리하며 부른 리셋일 수 있어 그대로 둔다.
    pub(super) fn reset_chain_of(&mut self, context_path: &str) {
        if self
            .chain
            .as_ref()
            .is_some_and(|c| c.context_path == context_path && c.waiting == Step::Delete)
        {
            unim_log!("XIM_HANDLER", "reset: 교체 버림");
            self.drop_chain();
        }
    }
}

/// 키를 앱에 보내고 응답을 청한다.
fn forward_key_sync<C: Connection + HasConnection>(
    server: &mut X11rbServer<C>,
    user_ic: &UserInputContext<UnimInputContext>,
    xev: &KeyPressEvent,
) -> Result<(), ServerError> {
    xim::ServerCore::send_req(
        server,
        user_ic.ic.client_win(),
        xim::Request::ForwardEvent {
            input_method_id: user_ic.ic.input_method_id().get(),
            input_context_id: user_ic.ic.input_context_id().get(),
            serial_number: 0,
            flag: xim::ForwardEventFlag::SYNCHRONOUS,
            xev: to_wire(xev),
        },
    )?;
    server.conn().flush().ok();
    Ok(())
}

/// 글을 확정하고 응답을 청한다.
fn commit_sync<C: Connection + HasConnection>(
    server: &mut X11rbServer<C>,
    user_ic: &UserInputContext<UnimInputContext>,
    text: &str,
) -> Result<(), ServerError> {
    server.commit_sync(&user_ic.ic, text)?;
    server.conn().flush().ok();
    Ok(())
}
