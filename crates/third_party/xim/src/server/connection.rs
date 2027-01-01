mod im_vec;

use crate::AHashMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::num::{NonZeroU16, NonZeroU32};
use xim_parser::{
    Attribute, AttributeName, ErrorCode, ForwardEventFlag, InputStyle, InputStyleList, Point,
    Request, XimWrite, attrs,
};

use self::im_vec::ImVec;
use crate::server::{Server, ServerCore, ServerError, ServerHandler};

pub struct InputContext {
    client_win: u32,
    app_win: Option<NonZeroU32>,
    app_focus_win: Option<NonZeroU32>,
    input_method_id: NonZeroU16,
    input_context_id: NonZeroU16,
    input_style: InputStyle,
    preedit_spot: Point,
    pub(super) preedit_started: bool,
    pub(super) prev_preedit_length: usize,
    /// UNIM patch: XIM_PREEDIT_START 를 보낸 뒤 XIM_PREEDIT_START_REPLY 를
    /// 기다리는 중인지. XIM 명세상 PreeditStart 는 동기 요청이므로 응답 전에
    /// PreeditDraw 를 보내면 ON-THE-SPOT 클라이언트가 이를 버리거나 Error 로
    /// 응답한다.
    pub(super) preedit_start_pending: bool,
    /// UNIM patch: 위 응답을 기다리는 동안 보류된 preedit 문자열.
    pub(super) pending_preedit: Option<String>,
    /// UNIM patch: PreeditStart 응답 대기 때문에 미뤄 둔 XIM_SYNC_REPLY.
    /// 동기 키 전달에서 SyncReply 를 먼저 보내면 클라이언트가 Error 로 응답한다.
    pub(super) pending_sync_reply: bool,
    /// UNIM patch: 이 IC 에 콜백 메시지(PreeditStart/Draw/Done)를 보낸 적이 있는지.
    /// `Server::preedit_flush_queued` 참고.
    pub(super) callbacks_unflushed: bool,
    /// UNIM patch: 이 IC 에 마지막으로 보낸 SetEventMask 값(forward, synchronous).
    pub(super) event_masks: core::cell::Cell<Option<(u32, u32)>>,
    locale: String,
}

impl InputContext {
    pub fn new(
        client_win: u32,
        input_method_id: NonZeroU16,
        input_context_id: NonZeroU16,
        locale: String,
    ) -> Self {
        Self {
            client_win,
            app_win: None,
            app_focus_win: None,
            input_method_id,
            input_context_id,
            input_style: InputStyle::empty(),
            preedit_spot: Point { x: 0, y: 0 },
            preedit_started: false,
            prev_preedit_length: 0,
            preedit_start_pending: false,
            pending_preedit: None,
            pending_sync_reply: false,
            callbacks_unflushed: false,
            event_masks: core::cell::Cell::new(None),
            locale,
        }
    }

    pub fn client_win(&self) -> u32 {
        self.client_win
    }

    pub fn app_win(&self) -> Option<NonZeroU32> {
        self.app_win
    }

    pub fn app_focus_win(&self) -> Option<NonZeroU32> {
        self.app_focus_win
    }

    pub fn preedit_spot(&self) -> Point {
        self.preedit_spot.clone()
    }

    pub fn input_method_id(&self) -> NonZeroU16 {
        self.input_method_id
    }

    pub fn input_context_id(&self) -> NonZeroU16 {
        self.input_context_id
    }

    pub fn input_style(&self) -> InputStyle {
        self.input_style
    }

    pub fn locale(&self) -> &str {
        self.locale.as_str()
    }
}

pub struct UserInputContext<T> {
    pub ic: InputContext,
    pub user_data: T,
}

impl<T> UserInputContext<T> {
    pub fn new(ic: InputContext, user_data: T) -> Self {
        Self { ic, user_data }
    }
}

fn set_ic_attrs(ic: &mut InputContext, ic_attributes: Vec<Attribute>) {
    for attr in ic_attributes {
        let name = if let Some(name) = attrs::get_name(attr.id) {
            name
        } else {
            log::warn!("Unknown attr id: {}", attr.id);
            continue;
        };

        match name {
            AttributeName::InputStyle => {
                if let Ok(style) = xim_parser::read(&attr.value) {
                    log::debug!("Style: {:?}", style);
                    ic.input_style = style;
                }
            }
            AttributeName::ClientWindow => {
                ic.app_win = xim_parser::read(&attr.value).ok().and_then(NonZeroU32::new);
            }
            AttributeName::FocusWindow => {
                ic.app_focus_win = xim_parser::read(&attr.value).ok().and_then(NonZeroU32::new);
            }
            AttributeName::PreeditAttributes => {
                let mut b = &attr.value[..];
                while !b.is_empty() {
                    match xim_parser::read::<Attribute>(b) {
                        Ok(attr) => {
                            b = &b[attr.size()..];
                            match attrs::get_name(attr.id) {
                                Some(AttributeName::SpotLocation) => {
                                    if let Ok(spot) = xim_parser::read(&attr.value) {
                                        log::debug!("Spot: {:?}", spot);
                                        ic.preedit_spot = spot;
                                    }
                                }
                                name => {
                                    log::warn!("Ignore unhandled preedit attr: {:?}", name);
                                }
                            }
                        }
                        Err(_) => {
                            break;
                        }
                    }
                }
            }
            name => {
                log::warn!("Ignore unhandled attr: {:?}", name);
            }
        }
    }
}

pub struct InputMethod<T> {
    pub(crate) locale: String,
    pub(crate) input_contexts: ImVec<UserInputContext<T>>,
}

impl<T> InputMethod<T> {
    pub fn new(locale: String) -> Self {
        Self {
            locale,
            input_contexts: ImVec::new(),
        }
    }

    pub fn clone_locale(&self) -> String {
        self.locale.clone()
    }

    pub fn new_ic(&mut self, ic: UserInputContext<T>) -> (NonZeroU16, &mut UserInputContext<T>) {
        self.input_contexts.new_item(ic)
    }

    pub fn remove_input_context(&mut self, ic_id: u16) -> Result<UserInputContext<T>, ServerError> {
        self.input_contexts
            .remove_item(ic_id)
            .ok_or(ServerError::ClientNotExists)
    }

    pub fn get_input_context(
        &mut self,
        ic_id: u16,
    ) -> Result<&mut UserInputContext<T>, ServerError> {
        self.input_contexts
            .get_item(ic_id)
            .ok_or(ServerError::ClientNotExists)
    }
}

pub struct XimConnection<T> {
    pub(crate) client_win: u32,
    pub(crate) disconnected: bool,
    pub(crate) input_methods: ImVec<InputMethod<T>>,
}

impl<T> XimConnection<T> {
    pub fn new(client_win: u32) -> Self {
        Self {
            client_win,
            disconnected: false,
            input_methods: ImVec::new(),
        }
    }

    pub fn disconnect<S: ServerCore + Server, H: ServerHandler<S, InputContextData = T>>(
        &mut self,
        server: &mut S,
        handler: &mut H,
    ) -> Result<(), ServerError> {
        for (_id, im) in self.input_methods.drain() {
            for (_id, ic) in im.input_contexts {
                handler.handle_destroy_ic(server, ic)?;
            }
        }

        self.disconnected = true;

        Ok(())
    }

    fn get_input_method(&mut self, id: u16) -> Result<&mut InputMethod<T>, ServerError> {
        self.input_methods
            .get_item(id)
            .ok_or(ServerError::ClientNotExists)
    }

    fn remove_input_method(&mut self, id: u16) -> Result<InputMethod<T>, ServerError> {
        self.input_methods
            .remove_item(id)
            .ok_or(ServerError::ClientNotExists)
    }

    pub(crate) fn handle_request<S: ServerCore, H: ServerHandler<S, InputContextData = T>>(
        &mut self,
        server: &mut S,
        req: Request,
        handler: &mut H,
    ) -> Result<(), ServerError> {
        if log::log_enabled!(log::Level::Trace) {
            log::trace!("<-: {:?}", req);
        } else {
            log::debug!("<-: {}", req.name());
        }

        match req {
            Request::Error {
                code,
                detail,
                flag: _,
                input_method_id: _,
                input_context_id: _,
            } => {
                // TODO: handle error

                log::error!("XIM ERROR! code: {:?}, detail: {}", code, detail);
            }

            Request::Connect { .. } => {
                server.send_req(
                    self.client_win,
                    Request::ConnectReply {
                        server_major_protocol_version: 1,
                        server_minor_protocol_version: 0,
                    },
                )?;
                handler.handle_connect(server)?;
            }

            Request::Disconnect {} => {
                self.disconnect(server, handler)?;
                server.send_req(self.client_win, Request::DisconnectReply {})?;
            }

            Request::Open { locale } => {
                let (input_method_id, _im) = self.input_methods.new_item(InputMethod::new(locale));

                server.send_req(
                    self.client_win,
                    Request::OpenReply {
                        input_method_id: input_method_id.get(),
                        im_attrs: vec![attrs::QUERY_INPUT_STYLE],
                        ic_attrs: vec![
                            attrs::INPUT_STYLE,
                            attrs::CLIENTWIN,
                            attrs::FOCUSWIN,
                            attrs::FILTER_EVENTS,
                            attrs::PREEDIT_ATTRIBUTES,
                            attrs::STATUS_ATTRIBUTES,
                            attrs::FONT_SET,
                            attrs::AREA,
                            attrs::AREA_NEEDED,
                            attrs::COLOR_MAP,
                            attrs::STD_COLOR_MAP,
                            attrs::FOREGROUND,
                            attrs::BACKGROUND,
                            attrs::BACKGROUND_PIXMAP,
                            attrs::SPOT_LOCATION,
                            attrs::LINE_SPACE,
                            attrs::SEPARATOR_OF_NESTED_LIST,
                        ],
                    },
                )?;
            }

            Request::CreateIc {
                input_method_id,
                ic_attributes,
            } => {
                let client_win = self.client_win;
                let im = self.get_input_method(input_method_id)?;
                let mut ic = InputContext::new(
                    client_win,
                    NonZeroU16::new(input_method_id).unwrap(),
                    NonZeroU16::new(1).unwrap(),
                    im.clone_locale(),
                );
                set_ic_attrs(&mut ic, ic_attributes);
                let input_style = ic.input_style;
                let ic = UserInputContext::new(ic, handler.new_ic_data(server, input_style)?);
                let (input_context_id, ic) = im.new_ic(ic);
                ic.ic.input_context_id = input_context_id;

                server.send_req(
                    ic.ic.client_win(),
                    Request::CreateIcReply {
                        input_method_id,
                        input_context_id: input_context_id.get(),
                    },
                )?;

                handler.handle_create_ic(server, ic)?;
            }

            Request::DestroyIc {
                input_context_id,
                input_method_id,
            } => {
                handler.handle_destroy_ic(
                    server,
                    self.get_input_method(input_method_id)?
                        .remove_input_context(input_context_id)?,
                )?;
                server.send_req(
                    self.client_win,
                    Request::DestroyIcReply {
                        input_method_id,
                        input_context_id,
                    },
                )?;
            }

            Request::Close { input_method_id } => {
                for (_id, ic) in self.remove_input_method(input_method_id)?.input_contexts {
                    handler.handle_destroy_ic(server, ic)?;
                }

                server.send_req(self.client_win, Request::CloseReply { input_method_id })?;
            }

            Request::QueryExtension {
                input_method_id, ..
            } => {
                // Extension not supported now
                server.send_req(
                    self.client_win,
                    Request::QueryExtensionReply {
                        input_method_id,
                        extensions: Vec::new(),
                    },
                )?;
            }
            Request::EncodingNegotiation {
                input_method_id,
                encodings,
                ..
            } => {
                log::debug!("Encodings: {:?}", encodings);

                match encodings
                    .iter()
                    .position(|e| e.starts_with("COMPOUND_TEXT"))
                {
                    Some(pos) => {
                        server.send_req(
                            self.client_win,
                            Request::EncodingNegotiationReply {
                                input_method_id,
                                category: 0,
                                index: pos as i16,
                            },
                        )?;
                    }
                    None => {
                        server.send_req(
                            self.client_win,
                            Request::EncodingNegotiationReply {
                                input_method_id,
                                category: 0,
                                index: -1,
                            },
                        )?;
                    }
                }
            }
            Request::ResetIc {
                input_method_id,
                input_context_id,
            } => {
                let ic = self
                    .get_input_method(input_method_id)?
                    .get_input_context(input_context_id)?;
                let ret = handler.handle_reset_ic(server, ic)?;
                server.send_req(
                    ic.ic.client_win(),
                    Request::ResetIcReply {
                        input_method_id,
                        input_context_id,
                        preedit_string: xim_ctext::utf8_to_compound_text(&ret),
                    },
                )?;
                // UNIM patch: 응답 앞에 보낸 조합 지우기가 libX11 큐에 갇혀 있으므로 푼다.
                server.preedit_flush_queued(&mut ic.ic)?;
            }
            Request::GetImValues {
                input_method_id,
                im_attributes,
            } => {
                let mut out = Vec::with_capacity(im_attributes.len());

                for name in im_attributes.into_iter().filter_map(attrs::get_name) {
                    match name {
                        AttributeName::QueryInputStyle => {
                            out.push(Attribute {
                                id: attrs::get_id(name),
                                value: xim_parser::write_to_vec(InputStyleList {
                                    styles: handler.input_styles().as_ref().to_vec(),
                                }),
                            });
                        }
                        _ => {
                            return server.error(
                                self.client_win,
                                ErrorCode::BadName,
                                "Unknown im attribute name".into(),
                                NonZeroU16::new(input_method_id),
                                None,
                            );
                        }
                    }
                }

                server.send_req(
                    self.client_win,
                    Request::GetImValuesReply {
                        input_method_id,
                        im_attributes: out,
                    },
                )?;
            }

            Request::GetIcValues {
                input_method_id,
                input_context_id,
                ic_attributes,
            } => {
                let ic = &self
                    .get_input_method(input_method_id)?
                    .get_input_context(input_context_id)?
                    .ic;
                let mut out = Vec::with_capacity(ic_attributes.len());

                for name in ic_attributes.into_iter().filter_map(attrs::get_name) {
                    match name {
                        AttributeName::InputStyle => out.push(Attribute {
                            id: attrs::get_id(name),
                            value: xim_parser::write_to_vec(ic.input_style()),
                        }),
                        AttributeName::ClientWindow => out.push(Attribute {
                            id: attrs::get_id(name),
                            value: xim_parser::write_to_vec(
                                ic.app_win().map_or(0, NonZeroU32::get),
                            ),
                        }),
                        AttributeName::FocusWindow => out.push(Attribute {
                            id: attrs::get_id(name),
                            value: xim_parser::write_to_vec(
                                ic.app_focus_win().map_or(0, NonZeroU32::get),
                            ),
                        }),
                        AttributeName::FilterEvents => out.push(Attribute {
                            id: attrs::get_id(name),
                            value: xim_parser::write_to_vec(handler.filter_events()),
                        }),
                        AttributeName::QueryInputStyle => {
                            return server.error(
                                self.client_win,
                                ErrorCode::BadName,
                                "Unknown ic attribute name".into(),
                                NonZeroU16::new(input_method_id),
                                None,
                            );
                        }
                        name => {
                            log::warn!("Unimplemented attribute {:?}", name);
                        }
                    }
                }

                server.send_req(
                    self.client_win,
                    Request::GetIcValuesReply {
                        ic_attributes: out,
                        input_method_id,
                        input_context_id,
                    },
                )?;
            }

            Request::SetIcValues {
                input_context_id,
                input_method_id,
                ic_attributes,
            } => {
                let ic = self
                    .get_input_method(input_method_id)?
                    .get_input_context(input_context_id)?;

                set_ic_attrs(&mut ic.ic, ic_attributes);

                server.send_req(
                    ic.ic.client_win(),
                    Request::SetIcValuesReply {
                        input_method_id,
                        input_context_id,
                    },
                )?;
                // UNIM patch: 클라이언트가 응답을 기다리는 동안 보낸 PreeditDraw 는
                // libX11 이 큐에 넣고 그리지 않는다. 응답 뒤에 큐를 비운다
                // (server.rs `preedit_flush_queued`).
                server.preedit_flush_queued(&mut ic.ic)?;

                handler.handle_set_ic_values(server, ic)?;
            }

            Request::SetIcFocus {
                input_method_id,
                input_context_id,
            } => {
                let ic = self
                    .get_input_method(input_method_id)?
                    .get_input_context(input_context_id)?;
                handler.handle_set_focus(server, ic)?;
            }

            Request::UnsetIcFocus {
                input_method_id,
                input_context_id,
            } => {
                let ic = self
                    .get_input_method(input_method_id)?
                    .get_input_context(input_context_id)?;
                handler.handle_unset_focus(server, ic)?;
            }

            // UNIM patch: PreeditStart 핸드셰이크 완료 — 보류해 둔 preedit 을 흘려보낸다.
            // 원본은 이 응답을 통째로 버려서(`// Ignore start reply`), PreeditStart 직후
            // 보낸 PreeditDraw 가 ON-THE-SPOT 클라이언트에서 유실됐다.
            Request::PreeditStartReply {
                input_method_id,
                input_context_id,
                ..
            } => {
                let owed_sync = {
                    let user_ic = self
                        .get_input_method(input_method_id)?
                        .get_input_context(input_context_id)?;
                    user_ic.ic.preedit_start_pending = false;
                    if let Some(pending) = user_ic.ic.pending_preedit.take() {
                        server.preedit_draw(&mut user_ic.ic, &pending)?;
                    }
                    core::mem::replace(&mut user_ic.ic.pending_sync_reply, false)
                };
                if owed_sync {
                    server.send_req(
                        self.client_win,
                        Request::SyncReply {
                            input_method_id,
                            input_context_id,
                        },
                    )?;
                }
            }

            Request::ForwardEvent {
                input_method_id,
                input_context_id,
                serial_number: _,
                flag,
                xev,
            } => {
                let ev = server.deserialize_event(&xev);
                let input_context = self
                    .get_input_method(input_method_id)?
                    .get_input_context(input_context_id)?;
                let consumed = handler.handle_forward_event(server, input_context, &ev)?;

                if !consumed {
                    server.send_req(
                        self.client_win,
                        Request::ForwardEvent {
                            input_method_id,
                            input_context_id,
                            serial_number: 0,
                            flag: ForwardEventFlag::empty(),
                            xev,
                        },
                    )?;
                }

                if flag.contains(ForwardEventFlag::SYNCHRONOUS) {
                    // UNIM patch: PreeditStart 응답을 기다리는 중이라면 SyncReply 를
                    // 미룬다. 먼저 보내면 클라이언트가 preedit 핸드셰이크 도중
                    // 동기 구간이 끝난 것으로 보고 Error 로 응답한다.
                    let deferred = {
                        let user_ic = self
                            .get_input_method(input_method_id)?
                            .get_input_context(input_context_id)?;
                        if user_ic.ic.preedit_start_pending {
                            user_ic.ic.pending_sync_reply = true;
                            true
                        } else {
                            false
                        }
                    };
                    if !deferred {
                        server.send_req(
                            self.client_win,
                            Request::SyncReply {
                                input_method_id,
                                input_context_id,
                            },
                        )?;
                    }
                }
            }

            Request::Sync {
                input_method_id,
                input_context_id,
            } => {
                server.send_req(
                    self.client_win,
                    Request::SyncReply {
                        input_method_id,
                        input_context_id,
                    },
                )?;
            }

            // UNIM patch: 원본은 이 응답을 버렸다. IC 가 이미 없으면 무시한다.
            Request::SyncReply {
                input_method_id,
                input_context_id,
            } => {
                if let Ok(ic) = self
                    .get_input_method(input_method_id)
                    .and_then(|im| im.get_input_context(input_context_id))
                {
                    handler.handle_sync_reply(server, ic)?;
                }
            }

            _ => {
                log::warn!("Unknown request: {:?}", req);
            }
        }

        Ok(())
    }
}

pub struct XimConnections<T> {
    pub(crate) connections: AHashMap<u32, XimConnection<T>>,
}

impl<T> Default for XimConnections<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> XimConnections<T> {
    pub fn new() -> Self {
        Self {
            connections: AHashMap::with_hasher(Default::default()),
        }
    }

    pub fn new_connection(&mut self, com_win: u32, client_win: u32) {
        self.connections
            .insert(com_win, XimConnection::new(client_win));
    }

    pub fn get_connection(&mut self, com_win: u32) -> Option<&mut XimConnection<T>> {
        self.connections.get_mut(&com_win)
    }

    pub fn remove_connection(&mut self, com_win: u32) -> Option<XimConnection<T>> {
        self.connections.remove(&com_win)
    }

    /// UNIM patch: 클라이언트 창 `client_win` 에 묶인 연결들의 com_win 목록.
    /// 클라이언트 창이 파괴됐을 때(DestroyNotify) 회수 대상을 찾는 데 쓴다.
    pub fn com_wins_of_client(&self, client_win: u32) -> Vec<u32> {
        self.connections
            .iter()
            .filter(|(_, c)| c.client_win == client_win)
            .map(|(com, _)| *com)
            .collect()
    }

    /// UNIM patch: 연결이 살아 있는 모든 입력 컨텍스트를 돈다(순서 없음).
    ///
    /// 핸들러 콜백 밖(예: 다른 프로세스가 보낸 확정 요청)에서 IC 의 preedit 을
    /// 지워야 할 때 쓴다. `InputContext::new` 로 다시 만든 IC 는 preedit 진행
    /// 상태가 없는 껍데기라 `preedit_draw` 가 아무것도 지우지 못한다. 찾는 기준은
    /// 호출자가 `user_data` 로 고른다 — `client_win` 은 X 서버가 끊긴 클라이언트의
    /// XID 를 다시 내주므로 혼자서는 IC 를 가려내지 못한다.
    pub fn input_contexts_mut(&mut self) -> impl Iterator<Item = &mut UserInputContext<T>> + '_ {
        self.connections
            .values_mut()
            .filter(|c| !c.disconnected)
            .flat_map(|c| c.input_methods.iter_mut())
            .flat_map(|im| im.input_contexts.iter_mut())
    }
}
