/**
 * UNIM GNOME Shell Extension
 *
 * TypeFIX(오타 보정) + 실시간 IME(한글 입력기) 통합 확장
 * IBus를 대체하여 Clutter.InputMethod 기반 네이티브 입력을 제공합니다.
 */

import GLib from 'gi://GLib';
import Gio from 'gi://Gio';
import Clutter from 'gi://Clutter';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import { Extension, gettext as _ } from 'resource:///org/gnome/shell/extensions/extension.js';

import { VirtualKeyboard } from './vkbd.js';
import { UnimIndicator } from './indicator.js';
import { UnimDbusIME } from './dbus_ime.js';
import { SURROUNDING_WORD_REPLACE_KEY } from './capabilities.js';
import { PopupView, unpackPopupRender } from './popup_view.js';
import { UnimInputMethod } from './unim_input_method.js';
import { KeyHandler } from './key_handler.js';
import { NotifyBridge, NOTIFY_BRIDGE_NAME, notifyAllowed } from './notify_bridge.js';
import { PreeditOverlay } from './preedit_overlay.js';
import { VoiceBar } from './voice_bar.js';
import { ScreenKeyboard } from './screen_keyboard.js';
// 한자/특수문자/이모지 popup 은 unim-popup-service (GTK4) 가 전담.
// GNOME extension 은 popup show/hide signal 만 PopupView 에 중계하고(preedit 불변),
// commit/cancel 결과는 daemon CommitText 시그널로 InputMethod 에 반영된다.
import { unimLog, unimError, unimProbe, isUnimDevelop } from './logging.js';
import { verifyReplaceExpectation } from './surrounding_facts.js';

/**
 * Wayland 컴포지터 위에서 도는지 판별한다.
 *
 * GNOME 50 (mutter 18) 에서 전역 `Meta.is_wayland_compositor()` 가 제거되고
 * 판별이 `MetaContext.get_wayland_compositor()` 로 옮겨갔다 — X11 이면 null 을
 * 준다. 이 함수가 없어진 줄 모르고 부르면 enable() 이 통째로 예외로 끝나
 * 확장은 "활성화됨" 으로 보이는데 한글이 한 글자도 안 들어간다.
 *
 * 45~49 도 계속 받쳐야 하므로 새 경로를 먼저 보고, 없으면 옛 함수로 떨어진다.
 * 둘 다 못 찾는 미래 버전에서는 세션 타입을 마지막 보루로 쓴다 — 판별에
 * 실패해 X11 로 오인하면 GNOME Wayland 에서 팝업이 아예 안 뜨고, 반대로
 * 오인하면 팝업이 두 번 그려진다.
 */
function isWaylandCompositor() {
    const context = global.backend?.get_context?.();
    if (context?.get_wayland_compositor)
        return context.get_wayland_compositor() !== null;
    if (Meta.is_wayland_compositor)                  // api-check: allow — 존재 확인
        return Meta.is_wayland_compositor();         // api-check: allow — 폴백 경로
    return GLib.getenv('XDG_SESSION_TYPE') === 'wayland';
}

/** ⌫ 가 일으킨 교체에서 그 ⌫ 를 떼기를 기다리는 상한(ms) */
const BACKSPACE_WAIT_MS = 2000;
/** 직접 삭제를 요청할 수 없는 칸에서 위 상한을 되풀이하는 횟수 — 지나면 뗌을 놓친 것으로 본다 */
const BACKSPACE_WAIT_ROUNDS = 5;
/** Ctrl+Z 가 낸 교체에서 그 Ctrl 을 떼기를 기다리는 상한(ms) */
const MODIFIER_WAIT_MS = 10000;

export default class UnimExtension extends Extension {
    constructor(metadata) {
        super(metadata);
        this._settings = null;
        this._shortcutIds = [];
        this._vkbd = null;
        this._indicator = null;

        // IME 모듈
        this._dbusIME = null;
        this._inputMethod = null;
        this._keyHandler = null;
        this._preeditOverlay = null;
        this._voiceBar = null;
        this._screenKeyboard = null;
        this._keypadPopup = null;
        // popup 자체는 unim-popup-service 가 표시한다. 이모지 팝업용 ZWSP preedit 우회책은
        // v3.5 에서 제거됨(GTK4 선택 삭제 원인) — _clearStaleZwspPreedit 만 방어로 남김.

        this._focusWindowId = 0;


        // 설정 리스너
        this._settingsChangedIds = [];

        // TypeFIX 상태
        this._conversionInProgress = false;
    }

    enable() {
        // 어느 사본이 로드됐는지 남긴다 — 사용자 디렉터리의 옛 사본(make dev-extension)이
        // 같은 UUID 의 시스템 설치본을 가리면 새 코드가 로드되지 않는데 겉으로는 구분이 안 된다
        // (2026-10-04 실측: 0.4.1 사본이 0.4.4 설치본을 가려 수정이 반영되지 않음).
        unimLog('EXTENSION', `Extension 활성화 시작... version=${this.metadata?.version ?? '?'} ` +
                             `path=${this.path ?? '?'}`);
        try {
            this._settings = this.getSettings();
            this._vkbd = new VirtualKeyboard();

            // 패널 인디케이터 — 항상 표시 (show-panel-indicator 설정 키 deprecated)
            this._addIndicator();

            // 음성 입력 막대 — unim-voice 상태 시그널 구독 (IME 모드 무관).
            //    한자·이모지 PopupView 와 같은 분기: **GNOME Wayland 에서만** 확장이 그린다.
            //    X11 에서는 popup-service(GTK4) 가 같은 시그널로 막대를 그리므로, 여기서도
            //    그리면 막대가 두 개 뜬다.
            if (isWaylandCompositor()) {
                this._voiceBar = new VoiceBar(this._settings);
                this._voiceBar.enable();
                // 화면 키보드 — 앱이 보낸 글쇠를 확장이 대신 친다. X11 에서는 앱이 직접 보낸다.
                this._screenKeyboard = new ScreenKeyboard();
                this._keypadPopup = new ScreenKeyboard('pad');
            }

            // TypeFIX 단축키
            this._bindAllShortcuts();

            // DBus 연결 (IME 모드 무관 — 인디케이터 모드 동기화 공용)
            this._connectDaemon();

            // IME 활성화 — 기본 켬이지만 Wayland 세션에서만 켠다(X11 은 GTK·XIM 프런트가 맡는다).
            if (this._imeWanted()) {
                this._enableIME();
            }

            // 실측 스위치 실시간 반영: 바뀌면 dbus_ime 가 현재 컨텍스트에 능력을 다시 선언한다.
            // 시그널 ID 는 _settingsChangedIds 에 쌓여 disable() 에서 해제된다.
            this._connectSettingChanged(SURROUNDING_WORD_REPLACE_KEY, () => {
                this._dbusIME?.setSurroundingWordReplace(this._readSurroundingWordReplace());
            });

            this._connectSettingChanged('enable-extension', () => this._bindAllShortcuts());

            this._connectSettingChanged('enable-ime', () => {
                if (this._imeWanted()) this._enableIME();
                else this._disableIME();
            });

            unimLog('EXTENSION', 'Extension 활성화 완료');
        } catch (e) {
            unimError('EXTENSION', `Enable 실패: ${e.message}`);
        }
    }

    /**
     * 데몬 D-Bus 세션을 만든다(IME 모드와 무관). 실패하면 인스턴스를 버리고 false.
     * enable() 과, 처음 연결에 실패한 뒤 데몬이 나타났을 때(`ensureDaemonSession`)가 공유한다.
     * @returns {boolean}
     * @private
     */
    _connectDaemon() {
        // PR #3 부터 emoji 트리거 키바인딩은 제거됨 (engine 이 직접 키 받음).
        this._dbusIME = new UnimDbusIME();
        // 대상③ 실측 스위치(HANJA_WORD_SPEC §6.5 (10)) — 연결·FocusIn 전에 주입해 첫 능력 선언부터 반영.
        this._dbusIME.setSurroundingWordReplace(this._readSurroundingWordReplace());
        // 데몬 교체(`--replace`)·재시작을 확장이 스스로 따라가게 한다.
        this._dbusIME.setDaemonLifecycleCallbacks({
            onReady: () => this._onDaemonReady(),
            onLost: () => this._onDaemonLost(),
        });
        const windowId = this._getActiveWindowId();
        const connected = this._dbusIME.connect(windowId, (isKorean) => {
            if (this._indicator) this._indicator._onModeChanged(isKorean);
        });
        if (!connected) {
            unimError('EXTENSION', 'unim-daemon DBus 연결 실패 — 모드 동기화 비활성');
            // 인스턴스를 버리기 전에 이름 감시를 걷는다 — 안 그러면 주인 없는
            // 감시가 남아 데몬이 떠도 아무도 받지 못하는 콜백을 부른다.
            this._dbusIME.destroy();
            this._dbusIME = null;
        } else {
            // 데몬에 프런트엔드 등록
            try {
                this._dbusIME.registerFrontend('gnome-shell');
            } catch (e) {
                console.warn(`[unim] RegisterFrontend 실패: ${e.message}`);
            }
            // 알림 브리지 — 구독이 만들어진 뒤에만 gnome-shell-notify 를 등록한다
            this._enableNotifyBridge();
        }
        return this._dbusIME !== null;
    }

    /**
     * 처음 데몬 연결에 실패해 `_dbusIME` 가 없는 상태에서 데몬이 나타나면 세션과 IME 경로를
     * 다시 세운다(인디케이터의 이름 감시가 부른다). 이미 있으면 아무것도 하지 않는다.
     */
    ensureDaemonSession() {
        if (this._dbusIME || !this._settings) return;
        if (this._connectDaemon() && this._imeWanted())
            this._enableIME();
    }

    disable() {
        this._clearOneShots();
        // IME 비활성화
        this._disableIME();

        // DBus 연결 종료 (enable() 본체에서 만든 instance — IME 모드 라이프사이클 외부)
        if (this._dbusIME) {
            // 데몬에 프런트엔드 해제 (실패 무시 — disable 중이라 데몬이 없을 수 있음)
            try {
                // 알림 브리지를 먼저 해제해야 데몬이 fdo 직접 경로로 돌아가 알림이 유실되지 않는다
                this._dbusIME.unregisterFrontend(NOTIFY_BRIDGE_NAME);
                this._dbusIME.unregisterFrontend('gnome-shell');
            } catch (_e) { /* no-op */ }
            this._dbusIME.destroy();
            this._dbusIME = null;
        }
        if (this._notifyBridge) {
            this._notifyBridge.destroy();
            this._notifyBridge = null;
        }

        if (this._voiceBar) {
            this._voiceBar.disable();
            this._voiceBar = null;
        }
        if (this._screenKeyboard) {
            this._screenKeyboard.destroy();
            this._screenKeyboard = null;
        }
        if (this._keypadPopup) {
            this._keypadPopup.destroy();
            this._keypadPopup = null;
        }

        // TypeFIX 단축키 해제
        this._unbindAllShortcuts();

        // 설정 리스너 정리
        for (const id of this._settingsChangedIds) {
            this._settings.disconnect(id);
        }
        this._settingsChangedIds = [];

        // 인디케이터 정리
        this._removeIndicator();

        this._settings = null;
        this._vkbd = null;
        unimLog('EXTENSION', 'Extension 비활성화 완료');
    }

    // ===========================================
    // IME 관리
    // ===========================================

    /**
     * IME 활성화
     *
     * 1. UnimInputMethod 생성 및 Mutter에 등록
     * 2. DBus InputContext 생성
     * 3. KeyHandler 시작
     * 4. 포커스 감시 시작
     */
    /**
     * IME 경로를 켤지 판정한다: `enable-ime` 가 켜져 있고 GNOME Wayland 세션일 때만.
     * 키가 true 여도 X11 에서는 Clutter.InputMethod 를 등록하지 않는다.
     * @returns {boolean}
     * @private
     */
    _imeWanted() {
        return this._settings?.get_boolean('enable-ime') === true && isWaylandCompositor();
    }

    _enableIME() {
        if (this._keyHandler) return; // 이미 활성화됨

        try {
            // 1. UnimInputMethod 생성 (Clutter.InputMethod 서브클래스, seat 등록은 KeyHandler가 담당)
            this._inputMethod = new UnimInputMethod();
            this._inputMethod.setRealKeyHandler((code, down) => {
                this._screenKeyboard?.realKey(code, down);
                this._keypadPopup?.realKey(code, down);
            });

            // 2. DBus 연결 (enable() 본체에서 이미 생성된 instance 사용)
            if (!this._dbusIME) {
                unimError('EXTENSION', 'unim-daemon DBus 미연결 — IME 활성화 불가');
                this._cleanupIME();
                return;
            }
            this._inputMethod.setDbusIME(this._dbusIME);

            // DBus 연결 성공 시 포커스가 있으면 인디케이터 활성화
            if (this._indicator && global.display.focus_window) {
                this._indicator.setInputActive(true);
            }

            // 3. 한자키 설정 읽기
            const hanjaKeysyms = this._loadHanjaKeysyms();

            // 4. KeyHandler 시작 (한자키는 엔진에 위임, 팝업은 인디케이터가 표시)
            this._keyHandler = new KeyHandler(this._dbusIME, this._inputMethod, {
                hanjaKeysyms,
            });
            this._keyHandler.enable();

            // 5. Preedit 오버레이 초기화
            this._preeditOverlay = new PreeditOverlay();
            this._preeditOverlay.enable();

            // 6. Popup view — **GNOME Wayland 에서만 활성화**.
            //    Mutter 가 wlr-layer-shell·input_popup_v2 모두 지원 안 해서 popup-service
            //    GTK4 popup 이 표시되지 않으므로 extension 이 PopupRenderPayload 평면 payload
            //    를 St 위젯으로 렌더한다. X11 환경에서는 popup-service GTK4 popup 이 정상
            //    표시되므로 PopupView 활성 시 popup 이 두 번 그려진다 — 따라서 X11 에서는
            //    PopupView 를 띄우지 않고 popup-service 에 위임.
            //    popup-service 는 양 환경 모두에서 origin (RPC 수신 + signal 발행).
            const isWayland = isWaylandCompositor();
            if (isWayland) {
                this._popupView = new PopupView({
                    selectHanja:         (i) => this._dbusIME.popupSelectHanja(i),
                    selectSpecial:       (i) => this._dbusIME.popupSelectSpecial(i),
                    commitEmoji:         (s) => this._dbusIME.popupCommitEmoji(s),
                    toggleHanjaBookmark: (i) => this._dbusIME.popupToggleHanjaBookmark(i),
                    popupChangePage:     (d) => this._dbusIME.popupChangePage(d),
                    togglePopupExpand:   ()  => this._dbusIME.popupToggleExpand(),
                    setEmojiCategory:    (i) => this._dbusIME.popupSetEmojiCategory(i),
                    // P3/P6: PopupView.hide() 안에서 호출하는 cancel RPC. 누락 시
                    // outside-click·정상 dismiss 양쪽 모두 daemon engine state 정리 실패.
                    cancelHanja:         ()  => this._dbusIME.popupCancelHanja(),
                    cancelSpecial:       ()  => this._dbusIME.popupCancelSpecial(),
                });
                this._inputMethod.setPopupVisibleQuery(() => this._popupView?.isVisible === true);
                unimLog('EXTENSION', 'PopupView 활성 (GNOME Wayland)');
            } else {
                this._popupView = null;
                unimLog('EXTENSION', 'PopupView 비활성 (X11) — popup-service GTK4 popup 이 전담');
            }

            // popup-service signal → PopupView. 이모지 팝업을 띄울 때 ZWSP preedit 을 세우던
            // 우회책(51d083b)은 제거됐다 — GTK4 GtkTextView 는 preedit-start 때 선택 영역을
            // 지워 한자키로 이모지가 뜬 순간 선택이 사라졌고, cursor-jump flush 가 ZWSP 를
            // 문서에 실제로 커밋하기도 했다(POPUP_SPEC v3.5). 팝업 표시는 IM 세션 상태와 무관하다.
            this._dbusIME.setPopupCallbacks({
                onShowHanja: (cursorRect) => {
                    if (this._popupView) this._popupView.show(cursorRect);
                },
                onShowSpecial: (cursorRect) => {
                    if (this._popupView) this._popupView.show(cursorRect);
                },
                onShowEmoji: (cursorRect) => {
                    // preedit 을 건드리지 않는다 — 선택 영역·문서 보존(v3.5).
                    if (this._popupView) this._popupView.show(cursorRect);
                },
                onHidePopup: () => {
                    this._clearStaleZwspPreedit();
                    if (this._popupView) this._popupView.hide();
                },
                onPopupRender: (parameters) => {
                    const payload = unpackPopupRender(parameters);
                    if (payload && this._popupView) {
                        this._popupView.update(payload);
                    }
                },
                onCommitText: (text) => {
                    // chord idle flush 등 비동기 commit 경로. daemon 이 InputContext path 로
                    // emit 한 CommitText 시그널을 받아 _inputMethod 로 직접 commit.
                    //
                    // 단 Reset 이 되쏘는 메아리는 걸러야 한다 — daemon 의 reset() 은 비운
                    // 조합을 CommitText 로도 발행하는데(crates/linux/unim-dbus/src/service/input_context.rs), 그 시점엔
                    // mutter 가 이미 제자리에 커밋한 뒤다. 메아리를 그대로 커밋하면 비동기
                    // 도착 시점의 캐럿(=클릭한 자리)에 같은 글자가 한 번 더 들어간다.
                    if (text && this._inputMethod) {
                        if (this._inputMethod.shouldSuppressCommitEcho(text)) {
                            unimLog('EXT', `CommitText 메아리 무시: len=${Array.from(text).length}`);
                            return;
                        }
                        this._inputMethod.commitText(text);
                    }
                },
                onUpdatePreedit: (text, _cursorPos, visible) => {
                    // chord idle flush preedit 유지 모드 — daemon 이 InputContext path 로
                    // emit 한 UpdatePreeditText 시그널을 받아 _inputMethod 로 preedit 갱신.
                    if (this._inputMethod) {
                        this._inputMethod.updatePreedit(visible ? text : '');
                    }
                },
                onReplaceSurrounding: (deleteBefore, deleteAfter, commitText, expectText) => {
                    // 대상③ 확정(HANJA_WORD_SPEC §2.4b.5) — 커서 앞 a자·뒤 b자를 지우고 확정한다.
                    // onAutoTypeFix 와 같은 포커스 게이트: 포커스가 없으면 버린다(문서 무변경).
                    // 실행 전에 마지막 surrounding 캐시로 `text[cursor-a .. cursor+b] == expect` 를
                    // 대조해 맞지 않으면 드롭한다(통합 계획 §2.1 F7). 로그는 a·b·길이만(평문 금지).
                    if (!this._inputMethod?._hasFocus) {
                        unimLog('EXT', `ReplaceSurrounding 버림: reason=nofocus, a=${deleteBefore}, b=${deleteAfter}`);
                        return;
                    }
                    const v = verifyReplaceExpectation(
                        this._inputMethod.getSurroundingCache(), deleteBefore, deleteAfter, expectText);
                    if (!v.ok) {
                        unimLog('EXT', `ReplaceSurrounding 버림: reason=${v.reason}, a=${deleteBefore}, b=${deleteAfter}, expectLen=${v.expectLen}, cacheLen=${v.cacheLen}`);
                        return;
                    }
                    this._inputMethod.replaceSurrounding(deleteBefore, deleteAfter, commitText);
                },
                onAutoTypeFix: (deleteChars, commitText, preeditText) => {
                    if (this._vkbd && this._inputMethod && this._inputMethod._hasFocus) {
                        // 민감 칸(비밀번호·PIN)에는 교체를 적용하지 않는다(fail-closed).
                        if (this._inputMethod.isSensitivePurpose()) {
                            unimLog('EXT', 'AutoTypeFix 버림: reason=sensitive');
                            return;
                        }
                        this._keyHandler?.armTypefixUndo();
                        // 앞 교체가 아직 돌고 있으면 버리지 않고 대기열에 직렬화한다(앞 교체의 commit 이 끝난 뒤 적용).
                        if (this._pendingReplace) {
                            this._replaceQueue.push({deleteChars, commitText, preeditText});
                            unimLog('EXT', `AutoTypeFix 대기열 적재: 대기=${this._replaceQueue.length}`);
                            return;
                        }
                        this._startReplace(deleteChars, commitText, preeditText);
                    }
                },
            });

            // 7. 포커스 감시 시작
            this._focusWindowId = global.display.connect(
                'notify::focus-window',
                this._onFocusWindowChanged.bind(this)
            );
            // 7. 포커스 상실 핸들러 (조합 중 텍스트 커밋)
            this._inputMethod.setFocusOutHandler(() => {
                // PR #3 부터 emoji popup 은 모달 grab 을 가지지 않으므로 자체 focus
                // 가로채기가 없다 — 한자/특수 팝업과 동일하게 일반 팝업 cleanup 경로
                // 를 따른다.
                this._cleanupPopups();
                // DBus FocusOut → 조합 중 텍스트 커밋
                const commit = this._dbusIME.focusOut();
                if (commit && commit.length > 0) {
                    this._inputMethod.commitText(commit);
                    return true;
                }
                return false;
            });

            // content purpose 변경 핸들러 (password/pin 등 필드 진입 시 데몬에 통지 →
            // ATF·한영전환 억제, crates/linux/unim-dbus/src/service/input_context.rs SetContentType 계약).
            this._inputMethod.setContentTypeHandler(p => this._dbusIME.setContentType(p));

            // 교체 취소(포커스 이탈·reset) — 진행 중 타이머를 끊고 보류 키를 정리한다.
            this._pendingReplace = null;
            this._replaceQueue = [];
            this._inputMethod.setReplaceCancelHandler((reason, discardQueue) => {
                // ⌫ 를 떼기를 기다리던 중이면, 캐럿이 옮겨지기 전인 지금 앞 글자를 지우고 아래에서 남은
                // 글을 확정한다. 창을 옮길 때도 mutter 는 포커스 이탈보다 reset 을 먼저 보낸다. 포커스 이탈만
                // 오는 경우에는 mutter 가 주변 글을 이미 버렸을 수 있어 삭제를 요청하지 않는다(NULL 참조).
                const p = this._pendingReplace;
                if (reason === 'reset' && p?.waiting &&
                    this._inputMethod.canDeleteSurrounding(p.deleteChars)) {
                    this._cancelReplaceTimers();
                    p.waiting = false;
                    this._inputMethod.deleteSurrounding(p.deleteChars);
                }
                // Ctrl 을 떼기를 기다리느라 아직 아무것도 지우지 않았다 — 캐럿이 옮겨진 자리를 지우지 않게 포기한다.
                if (reason === 'reset' && p?.waiting && p.afterModifiers) {
                    this._abandonReplace();
                    return;
                }
                if (reason === 'reset' && this._pendingReplace &&
                    (this._pendingReplace.waiting || this._inputMethod.hasPendingSelfBackspaces())) {
                    // 주입한 BS 가 아직 다 돌아오지 않았거나 ⌫ 를 떼기를 기다리느라 보내지도 않았다 —
                    // 지금 확정하면 늦게 온 BS 가 방금 넣은 글을 지우거나, 지울 글이 그대로 남는다.
                    // 타이머·자가 BS 계수를 그대로 두고, 타이머 시점에 preedit 몫을 확정(commit)하게 표시한다.
                    this._pendingReplace.finalize = true;
                    unimLog('EXT', 'AutoTypeFix reset: 자가 BS 대기 중 — 타이머 시점에 확정');
                    return;
                }
                this._cancelReplaceTimers();
                // reset(같은 필드·포커스 유지)이면 남은 글을 즉시 확정한다. 그 밖(포커스 이탈)은 버린다.
                if (reason === 'reset') this._flushPendingReplace();
                this._pendingReplace = null;
                this._replaceQueue = [];
                this._keyHandler?.cancelReplaceHold(discardQueue);
            });

            // 8. 리셋 핸들러 (입력 필드 내 리셋 시 팝업 정리)
            this._inputMethod.setResetHandler(() => {
                this._cleanupPopups();
            });

            // 같은 윈도우 내 클릭 시 reset 트리거는 unim_input_method.js 의
            // vfunc_set_cursor_location 안 cursor-jump 감지 로직이 담당.
            // (이전엔 global.stage button-press hook 시도했으나 mutter compositor 가
            // user app window click 을 stage 에 안 전달해 fire 되지 않아 폐기.)

            this._inputMethod.setActive(true);
            // 인디케이터: 이제 포커스 기반 "입력 대기/입력 중" 표시가 유효하다.
            this._indicator?.setImeEnabled(true);
            unimLog('EXTENSION', 'IME 활성화 완료');
        } catch (e) {
            unimError('EXTENSION', `IME 활성화 실패: ${e.message}`);
            this._cleanupIME();
        }
    }

    /**
     * IME 비활성화
     */
    _disableIME() {
        this._cleanupIME();
        unimLog('EXTENSION', 'IME 비활성화');
    }

    /**
     * IME 자원 정리
     * @private
     */
    /**
     * 한 번 도는 타임아웃을 등록하고 id 를 보관한다. disable/IME 정리 때
     * `_clearOneShots` 가 제거한다 — 정리 뒤 콜백이 돌아 해제된 IM 에 글을
     * 넣거나 TypeError 를 내는 것을 막는다(GNOME 확장 심사 규칙과도 같다).
     * @private
     */
    _addOneShot(priority, ms, fn) {
        if (!this._oneShots) this._oneShots = new Set();
        const id = GLib.timeout_add(priority, ms, () => {
            this._oneShots?.delete(id);
            if (!this._inputMethod) return GLib.SOURCE_REMOVE;
            return fn();
        });
        this._oneShots.add(id);
        return id;
    }

    /** @private */
    /**
     * 교체 1건 시작 — BS 주입 후 50ms 에 commit, 10ms 뒤 preedit. 끝나면 `_finishReplace` 가 대기열을 잇는다.
     * 사용자의 ⌫ 가 아직 눌려 있으면(⌫ 가 일으킨 되돌리기) 뗄 때까지 주입을 미룬다.
     * @private
     */
    _startReplace(deleteChars, commitText, preeditText) {
        const gen = this._inputMethod.getFieldGen();
        const pending = {gen, commitText: commitText ?? '', preeditText: preeditText ?? '', finalize: false, waiting: false};
        this._pendingReplace = pending;
        // 타이머 콜백 공통 게이트 — 세대가 바뀌었거나 포커스가 없거나 민감 칸이면
        // 아무것도 넣지 않고 보류 키를 버린다(새 필드로 재생되면 안 된다).
        const stale = () => {
            const im = this._inputMethod;
            if (!im || !im._hasFocus || im.getFieldGen() !== gen || im.isSensitivePurpose()) {
                unimLog('EXT', 'AutoTypeFix 지연 적용 버림: reason=stale');
                this._replaceTimerIds = [];
                this._pendingReplace = null;
                this._replaceQueue = [];
                this._keyHandler?.cancelReplaceHold(true);
                return true;
            }
            return false;
        };
        // 평문 금지(HANJA_WORD_SPEC §2.8) — 길이만 남긴다.
        unimLog('EXT', `AutoTypeFix 적용: bs=${deleteChars}, commitLen=${Array.from(commitText ?? '').length}, preeditLen=${Array.from(preeditText ?? '').length}`);
        // 한자 단어 교체 잔상 방지: 남은 preedit(조합 중인 음절)이 있으면 BS 보다 먼저 지운다.
        if (this._inputMethod._preeditText?.length) {
            this._inputMethod.clearPreedit();
        }
        const im = this._inputMethod;
        // 아직 눌려 있으면 주입해도 버려진다 — 되는 칸이면 앱에 직접 삭제를 요청하고, 아니면 더 기다린다.
        const resume = released => {
            const direct = !released && im.canDeleteSurrounding(deleteChars);
            if (!released && !direct) return false;
            this._cancelReplaceTimers();
            if (stale()) return true;
            pending.waiting = false;
            if (direct) im.deleteSurrounding(deleteChars);
            else this._injectBackspaces(deleteChars);
            this._applyReplaceText(pending, stale);
            return true;
        };
        if (deleteChars > 0 && this._commandModifierHeld()) {
            this._replaceAfterModifiers(pending, deleteChars, stale);
            return;
        }
        if (deleteChars > 0 && im.waitBackspaceRelease(resume)) {
            pending.waiting = true;
            pending.deleteChars = deleteChars;
            const hold = () => this._keyHandler?.holdForReplace(BACKSPACE_WAIT_MS + 1000);
            const arm = left => {
                hold();
                this._replaceTimerIds = [this._addOneShot(GLib.PRIORITY_HIGH, BACKSPACE_WAIT_MS, () => {
                    this._replaceTimerIds = [];
                    // 끝까지 뗌이 오지 않으면 놓친 것으로 보고 주입한다.
                    if (!resume(false)) {
                        if (left > 0) arm(left - 1);
                        else resume(true);
                    }
                    return GLib.SOURCE_REMOVE;
                })];
            };
            arm(BACKSPACE_WAIT_ROUNDS - 1);
            return;
        }
        this._injectBackspaces(deleteChars);
        this._applyReplaceText(pending, stale);
    }

    /** Ctrl·Alt·Super 가 눌려 있는가. @private */
    _commandModifierHeld() {
        const M = Clutter.ModifierType;
        return (global.get_pointer()[2] & (M.CONTROL_MASK | M.MOD1_MASK | M.MOD4_MASK)) !== 0;
    }

    /**
     * Ctrl+Z 가 낸 교체(교정 되돌리기). Ctrl 이 눌린 채 BackSpace 를 주입하면 앱이 Ctrl+BackSpace 로 받아
     * 낱말을 통째로 지운다. 되는 칸이면 앱에 직접 삭제를 요청하고, 아니면(터미널) 뗄 때까지 기다린다.
     * @private
     */
    _replaceAfterModifiers(pending, deleteChars, stale) {
        const im = this._inputMethod;
        if (im.canDeleteSurrounding(deleteChars)) {
            im.deleteSurrounding(deleteChars);
            this._applyReplaceText(pending, stale);
            return;
        }
        pending.waiting = true;
        pending.afterModifiers = true;
        pending.deleteChars = deleteChars;
        this._keyHandler?.holdForReplace(MODIFIER_WAIT_MS + 1000);
        const deadline = Date.now() + MODIFIER_WAIT_MS;
        const poll = () => {
            this._replaceTimerIds = [this._addOneShot(GLib.PRIORITY_HIGH, 20, () => {
                this._replaceTimerIds = [];
                if (stale()) return GLib.SOURCE_REMOVE;
                if (!this._commandModifierHeld()) {
                    pending.waiting = false;
                    this._injectBackspaces(deleteChars);
                    this._applyReplaceText(pending, stale);
                } else if (Date.now() < deadline) {
                    poll();
                } else {
                    this._abandonReplace();
                }
                return GLib.SOURCE_REMOVE;
            })];
        };
        poll();
    }

    /**
     * BackSpace 를 보내기 전인 교체를 포기한다. 되돌리기였으면 이미 지운 조합만 되살려 교정된 글을
     * 그대로 둔다. 뒤에 기다리는 교체는 이 교체가 끝났다고 보고 만든 것이라 함께 버린다.
     * @private
     */
    _abandonReplace() {
        unimLog('EXT', 'AutoTypeFix 교체 포기: 수식키를 떼기 전에 끝남');
        this._cancelReplaceTimers();
        this._replaceQueue = [];
        const live = this._keyHandler?.undoPreedit;
        if (live) this._inputMethod?.commitText(live);
        this._finishReplace();
    }

    /** 가상 키보드로 BackSpace 를 보낸다. @private */
    _injectBackspaces(deleteChars) {
        // self-feedback 차단: vkbd 가 보낼 backspace 가 IM filter 로 재진입할 때 엔진을 거치지 않게 사전 등록
        this._inputMethod.expectSelfBackspaces(deleteChars);
        this._vkbd.backspaceMultiple(deleteChars);
    }

    /** 삭제 요청 뒤 commit·preedit 을 시차를 두고 넣는다. @private */
    _applyReplaceText(pending, stale) {
        this._keyHandler?.holdForReplace(1000);
        const t1 = this._addOneShot(GLib.PRIORITY_HIGH, 50, () => {
            this._replaceTimerIds = [];
            if (stale()) return GLib.SOURCE_REMOVE;
            if (pending.commitText.length > 0) {
                const c = pending.commitText;
                pending.commitText = '';
                this._inputMethod.commitText(c);
            }
            if (pending.preeditText.length > 0) {
                if (pending.finalize) {
                    this._flushPendingReplace();
                    this._finishReplace();
                    return GLib.SOURCE_REMOVE;
                }
                const t2 = this._addOneShot(GLib.PRIORITY_HIGH, 10, () => {
                    this._replaceTimerIds = [];
                    if (stale()) return GLib.SOURCE_REMOVE;
                    if (pending.finalize) {
                        this._flushPendingReplace();
                    } else {
                        this._inputMethod?.updatePreedit(pending.preeditText);
                    }
                    this._finishReplace();
                    return GLib.SOURCE_REMOVE;
                });
                this._replaceTimerIds = [t2];
            } else {
                this._finishReplace();
            }
            return GLib.SOURCE_REMOVE;
        });
        this._replaceTimerIds = [t1];
    }

    /** 교체 1건 종료 — 대기열에 다음 교체가 있으면 이어 시작하고, 없으면 보류를 푼다. */
    _finishReplace() {
        this._pendingReplace = null;
        const next = this._replaceQueue.shift();
        const im = this._inputMethod;
        if (next && im?._hasFocus && !im.isSensitivePurpose()) {
            this._startReplace(next.deleteChars, next.commitText, next.preeditText);
            return;
        }
        this._replaceQueue = [];
        this._keyHandler?.releaseReplaceHold();
    }

    /**
     * reset 이 교체 도중에 왔을 때 남은 단계를 동기로 적용한다. BS 는 이미 나갔으므로 취소하면
     * 글자가 사라진다. preedit 몫은 조합으로 세우지 않고 commit 으로 확정한다. 필드 세대가 바뀌었거나
     * 포커스가 없거나 민감 칸이면 버린다.
     * 엔진에는 그 조합이 남아 있으므로 일반 reset 경로(vfunc_reset)와 같이 메아리 가드를 세우고
     * 데몬 reset 을 보낸다 — 데몬이 되쏘는 CommitText 는 가드가 걸러 두 번 들어가지 않는다.
     * @private
     */
    _flushPendingReplace() {
        const p = this._pendingReplace;
        this._pendingReplace = null;
        const im = this._inputMethod;
        if (!p || !im || !im._hasFocus || im.getFieldGen() !== p.gen || im.isSensitivePurpose()) {
            if (p) unimLog('EXT', 'AutoTypeFix reset 확정 버림: reason=stale');
            return;
        }
        const all = (p.commitText ?? '') + (p.preeditText ?? '');
        unimLog('EXT', `AutoTypeFix reset 확정: commitLen=${Array.from(p.commitText ?? '').length}, preeditLen=${Array.from(p.preeditText ?? '').length}`);
        if (all.length > 0) im.commitText(all);
        if (p.preeditText && p.preeditText.length > 0) {
            im._armCommitEchoGuard(p.preeditText);
            this._dbusIME?.reset();
        }
    }

    /** 진행 중인 AutoTypeFix 교체 타이머(50ms·10ms)를 취소한다. */
    _cancelReplaceTimers() {
        this._inputMethod?.cancelBackspaceWait();
        const ids = this._replaceTimerIds;
        this._replaceTimerIds = [];
        if (!ids || !this._oneShots) return;
        for (const id of ids) {
            if (this._oneShots.delete(id)) GLib.source_remove(id);
        }
    }

    _clearOneShots() {
        if (!this._oneShots) return;
        for (const id of this._oneShots) GLib.source_remove(id);
        this._oneShots.clear();
    }

    _cleanupIME() {
        this._clearOneShots();
        this._inputMethod?.cancelBackspaceWait();
        this._replaceTimerIds = [];
        this._pendingReplace = null;
        this._replaceQueue = [];
        // 인디케이터 비활성 — IME 경로가 없으면 데몬 연결·모드를 그대로 보인다.
        if (this._indicator) {
            this._indicator.setImeEnabled(false);
            this._indicator.setInputActive(false);
        }

        // (이모지 accelerator는 disable()이 정리 — IME 토글 시 유지)

        // 포커스 감시 해제
        if (this._focusWindowId > 0) {
            global.display.disconnect(this._focusWindowId);
            this._focusWindowId = 0;
        }

        // KeyHandler 정리
        if (this._keyHandler) {
            this._keyHandler.destroy();
            this._keyHandler = null;
        }

        // Preedit 오버레이 정리
        if (this._preeditOverlay) {
            this._preeditOverlay.disable();
            this._preeditOverlay = null;
        }

        // PopupView 정리 — GNOME Wayland 환경에서 extension 이 직접 렌더한 popup.
        // popup-service 측 dismiss 는 CancelHanja/CancelSpecialChar RPC 로 별도 처리됨.
        this._inputMethod?.setPopupVisibleQuery(null);
        if (this._popupView) {
            this._popupView.destroy();
            this._popupView = null;
        }

        // 구버전이 세운 ZWSP preedit 잔재 정리(방어).
        this._clearStaleZwspPreedit();

        // (DBus 연결 자체는 disable()이 정리 — IME 토글 시 유지하여 emoji 단축키 보존)

        // InputMethod Wrapper 정리
        if (this._inputMethod) {
            this._inputMethod.destroyPoke();   // 빈 preedit 왕복(S0b)의 타이머·idle 소스 제거
            this._inputMethod.setActive(false);
            this._inputMethod = null;
        }
    }

    // ===========================================
    // 포커스 관리
    // ===========================================

    /**
     * 창 포커스 변경 시 호출
     * @private
     */
    _onFocusWindowChanged() {
        const focusWindow = global.display.focus_window;
        if (isUnimDevelop()) {
            unimProbe('win_focus_notify',
                `has_window=${focusWindow ? 1 : 0} im_focus=${this._inputMethod?.hasFocus() ? 1 : 0}`);
        }

        // popup-service 가 자체 outside-click dismiss 처리. focus null 케이스도 popup-service
        // 가 GTK4 grab 으로 직접 캡처하므로 GNOME extension 은 별도 분기 불필요.
        // 실제 창 전환 시 ZWSP preedit 잔재만 정리.
        this._cleanupPopups();

        if (!focusWindow) {
            // 포커스 없음 (바탕화면 등) → 인디케이터 비활성
            if (this._indicator) this._indicator.setInputActive(false);
            if (this._dbusIME?.isConnected) {
                const commit = this._dbusIME.focusOut();
                if (commit && this._inputMethod) {
                    this._inputMethod.commitText(commit);
                }
            }
            this._preeditOverlay?.hide();
            return;
        }

        const windowId = this._getWindowId(focusWindow);

        // 포커스 전환: focusOut → focusIn → 인디케이터 활성
        if (this._dbusIME?.isConnected) {
            const commit = this._dbusIME.focusOut();
            if (commit && this._inputMethod) {
                this._inputMethod.commitText(commit);
            }
            this._dbusIME.focusIn(windowId);
            unimProbe('win_focus_in_sent', `im_focus=${this._inputMethod?.hasFocus() ? 1 : 0}`);
            if (this._indicator) this._indicator.setInputActive(true);
            // 창 FocusIn 은 엔진의 낡음(stale)을 세운다. mutter 가 새 필드의 set_surrounding 을 이보다
            // 먼저 넘겼다면 그 스냅샷으로 낡음이 안 풀리므로, 같은 필드 세대의 마지막 스냅샷을 한 번
            // 더 보낸다(포커스 없음·비밀번호 칸·그 뒤 힌트·커밋이 있었으면 안 보낸다).
            this._inputMethod?.resendSurroundingFacts('win_focus_in');
        }

        this._preeditOverlay?.hide();
    }

    /**
     * 포커스 손실·리셋 시 popup 정리. PopupView hide + popup-service 측 한자/특수 상태
     * cleanup RPC + emoji ZWSP preedit 잔재 제거.
     * @private
     */
    _cleanupPopups() {
        if (this._popupView) {
            this._popupView.hide();
        }
        if (this._dbusIME) {
            // popup-service forward 가 popup_state 비활성 시 no-op 처리하므로 idempotent.
            this._dbusIME.popupCancelHanja();
            this._dbusIME.popupCancelSpecial();
        }
        this._clearStaleZwspPreedit();
    }

    /**
     * preedit 이 ZWSP(U+200B) 한 글자일 때만 지운다 — 이모지 팝업이 더는 ZWSP 를 세우지
     * 않지만, 진짜 조합 중 preedit 을 건드리지 않도록 정확히 ZWSP 일 때만 방어적으로 정리.
     * @private
     */
    _clearStaleZwspPreedit() {
        if (this._inputMethod?._preeditText === '\u200B') {
            this._inputMethod.clearPreedit();
        }
    }

    /**
     * 현재 활성 창의 ID 생성
     * @returns {string}
     * @private
     */
    /**
     * 데몬이 다시 떠서 프록시가 복구됐을 때.
     *
     * InputContext 는 데몬과 함께 사라졌다가 새로 만들어진다. 확장 쪽 배선
     * (콜백·KeyHandler·InputMethod)은 같은 UnimDbusIME 인스턴스를 붙들고 있어
     * 그대로 살아 있지만, 데몬 쪽에만 있던 상태는 다시 심어야 한다.
     * @private
     */
    _onDaemonReady() {
        if (!this._dbusIME) return;
        try {
            this._dbusIME.registerFrontend('gnome-shell');
        } catch (e) {
            console.warn(`[unim] 재연결 후 RegisterFrontend 실패: ${e.message}`);
        }
        // 데몬 재시작으로 등록 목록이 비었다 — 브리지가 켜져 있으면 다시 등록한다
        this._registerNotifyBridge();
        // 켜 두었어야 할 IME 경로가 (처음 연결 전 등으로) 아직 없으면 지금 세운다.
        if (!this._inputMethod && this._imeWanted())
            this._enableIME();
        // IME 를 쓰고 있을 때만 포커스를 되살린다 — 꺼둔 상태에서 포커스를
        // 심으면 데몬이 쓰지도 않을 컨텍스트를 활성으로 본다.
        if (this._inputMethod) {
            try {
                this._dbusIME.focusIn(this._getActiveWindowId());
            } catch (e) {
                console.warn(`[unim] 재연결 후 FocusIn 실패: ${e.message}`);
            }
        }
        unimLog('EXTENSION', 'unim-daemon 재연결 — 프런트엔드 등록·포커스 복원');
    }

    // ===========================================
    // 상황 알림 (NOTIFY_SPEC §3.3 P2)
    // ===========================================

    /**
     * 알림 브리지를 만들고 `Notify` 시그널 구독 뒤 `gnome-shell-notify` 를 등록한다.
     * 이 셸이 MessageTray API 를 지원하지 않으면 만들지 않는다 → 등록도 없어 데몬 fdo 폴백.
     * @private
     */
    _enableNotifyBridge() {
        if (!this._dbusIME || this._notifyBridge) return;
        if (!NotifyBridge.supported()) {
            unimLog('EXTENSION', 'MessageTray 미지원 — 알림 브리지 없음(데몬 fdo 폴백)');
            return;
        }
        this._notifyBridge = new NotifyBridge({
            getNotifyConfig: () => this._getNotifyConfig(),
        });
        this._dbusIME.setOnNotify((kind, title, body, durationMs, flags) =>
            this._notifyBridge?.onNotifySignal(kind, title, body, durationMs, flags));
        this._registerNotifyBridge();
    }

    /**
     * 브리지가 켜져 있으면(확장 활성 + Notify 구독 존재) `gnome-shell-notify` 를 등록한다.
     * 멱등 — enable·데몬 재연결(_onDaemonReady)에서 호출한다.
     * @private
     */
    _registerNotifyBridge() {
        if (!this._notifyBridge || !this._dbusIME) return;
        if (!this._dbusIME.hasNotifySubscription()) return;
        this._dbusIME.registerFrontend(NOTIFY_BRIDGE_NAME);
    }

    /**
     * 데몬 설정 캐시의 `engine.notify` (없으면 null).
     * @returns {object|null}
     * @private
     */
    _getNotifyConfig() {
        const cfg = this._dbusIME ? this._dbusIME.getCachedConfig() : null;
        return cfg && cfg.engine && cfg.engine.notify ? cfg.engine.notify : null;
    }

    /**
     * 확장 로컬 `feature_result` 알림 (TypeFIX 수동 변환·사용자 사전 등록 결과).
     *
     * gschema `show-notification` **AND** 데몬 `engine.notify`(enabled·events 의 feature_result)
     * 둘 다 켜져야 뜬다(E1). `engine.notify.show_text` 가 꺼져 있으면(기본·설정 미확인 포함)
     * 입력 텍스트가 없는 `maskedBody` 를 쓴다 — 알림 문구에 사용자 텍스트가 새지 않게(D1).
     *
     * @param {string} title
     * @param {string} textBody - 텍스트 포함 문구 (show_text=true 일 때만 쓰임)
     * @param {string} maskedBody - 텍스트 없는 문구
     * @private
     */
    _notifyFeatureResult(title, textBody, maskedBody) {
        if (!this._settings?.get_boolean('show-notification')) return;
        const cfg = this._getNotifyConfig();
        if (!notifyAllowed(cfg, 'feature_result')) return;
        const body = cfg && cfg.show_text === true ? textBody : maskedBody;
        if (this._notifyBridge) {
            this._notifyBridge.show(title, body);
            unimLog('NOTIFY', '[Notify] kind=feature_result 경로=extension');
        } else {
            Main.notify(title, body);
        }
    }

    /**
     * 데몬이 사라졌을 때. 팝업 정리는 dbus_ime 가 HidePopup 경로로 이미 했다.
     * @private
     */
    _onDaemonLost() {
        unimLog('EXTENSION', 'unim-daemon 소멸 — 재등장 대기');
    }

    _getActiveWindowId() {
        const focusWindow = global.display.focus_window;
        return focusWindow ? this._getWindowId(focusWindow) : '';
    }

    /**
     * Meta.Window에서 고유 ID 생성
     * @param {Meta.Window} metaWindow
     * @returns {string}
     * @private
     */
    _getWindowId(metaWindow) {
        try {
            const wmClass = metaWindow.get_wm_class() || '';
            const stableSeq = metaWindow.get_stable_sequence?.() || 0;
            return `${wmClass}:${stableSeq}`;
        } catch (e) {
            return `unknown:${Date.now()}`;
        }
    }


    // ===========================================
    // 유틸리티
    // ===========================================

    /**
     * 한자키 keysym 목록을 설정에서 로드
     * @returns {number[]}
     * @private
     */
    _loadHanjaKeysyms() {
        // 기본값: Hangul_Hanja + F9
        const defaults = [Clutter.KEY_Hangul_Hanja, Clutter.KEY_F9];

        try {
            // daemon에서 설정 읽기
            if (this._dbusIME?.isConnected) {
                const hanjaKeysStr = this._dbusIME.getConfig('hanja_keys');
                if (hanjaKeysStr) {
                    // "Hanja,F9" 형태의 문자열 → keysym 배열로 변환
                    const keyNames = hanjaKeysStr.split(',').map(s => s.trim());
                    const keysyms = keyNames.map(name => {
                        const sym = Clutter[`KEY_${name}`] || Clutter[`KEY_Hangul_${name}`];
                        return sym;
                    }).filter(s => s !== undefined);

                    if (keysyms.length > 0) return keysyms;
                }
            }
        } catch (e) {
            unimLog('EXTENSION', `한자키 설정 로드 실패, 기본값 사용: ${e.message}`);
        }

        return defaults;
    }

    /**
     * 대상③ 스위치(`surrounding-word-replace`, 기본 켬) 읽기. 스키마가 옛것(키 없음)이면 false —
     * 키가 없는 스키마에서 get_boolean 은 치명 오류라 has_key 로 먼저 확인한다.
     * @returns {boolean}
     * @private
     */
    _readSurroundingWordReplace() {
        try {
            if (!this._settings?.settings_schema?.has_key(SURROUNDING_WORD_REPLACE_KEY)) return false;
            return this._settings.get_boolean(SURROUNDING_WORD_REPLACE_KEY) === true;
        } catch (e) {
            unimError('EXTENSION', `${SURROUNDING_WORD_REPLACE_KEY} 읽기 실패, false 사용: ${e.message}`);
            return false;
        }
    }

    /**
     * 설정 변경 리스너 등록 (정리 자동화)
     * @private
     */
    _connectSettingChanged(key, callback) {
        const id = this._settings.connect(`changed::${key}`, callback);
        this._settingsChangedIds.push(id);
    }

    // ===========================================
    // 패널 인디케이터
    // ===========================================

    _addIndicator() {
        if (!this._indicator) {
            this._indicator = new UnimIndicator(this);
            Main.panel.addToStatusArea('unim', this._indicator);
        }
    }

    _removeIndicator() {
        if (this._indicator) {
            this._indicator.destroy();
            this._indicator = null;
        }
    }

    // ===========================================
    // TypeFIX 기능 (기존 유지)
    // ===========================================

    // ===========================================
    // 이모지 팝업 (extension 은 단순 receiver)
    //
    // 트리거: 한자 키가 idle (preedit/조합 비어있음) 상태에서 눌릴 때.
    // 엔진의 press_key.rs Hanja 분기가 start_emoji_popup() 을 호출한다.
    // 별도 단축키 트리거는 제공하지 않는다.
    // ===========================================

    // 바인딩하지 않는 경우: `enable-extension` 이 꺼져 있으면 셋 다(죽은 키로 남기지 않는다),
    // X11 세션이면 변환 단축키 둘(변환은 Clutter.InputMethod 경로 전용이라 X11 에서는 할 일이 없고,
    // 가로채면 앱에 키만 안 간다). 사전 등록 단축키는 IME 없이 데몬만 부르므로 X11 에서도 둔다.
    _bindAllShortcuts() {
        this._unbindAllShortcuts();
        if (!this._settings?.get_boolean('enable-extension')) return;
        if (isWaylandCompositor()) {
            this._bindShortcut('shortcut-normal', false);
            this._bindShortcut('shortcut-normal-reverse', true);
        }
        this._bindRegisterUserDictShortcut();
    }

    // 값이 비어 있으면 "사용 안 함"이다. 그래도 바인딩은 걸어 둔다: Mutter 가 빈 accelerator 를
    // 동작 없음으로 처리하고, 설정이 나중에 채워지면 재시작 없이 바로 살아난다.
    _bindShortcut(settingKey, isReverse) {
        Main.wm.addKeybinding(
            settingKey,
            this._settings,
            Meta.KeyBindingFlags.NONE,
            Shell.ActionMode.ALL,
            () => this._onShortcutTriggered(isReverse)
        );

        this._shortcutIds.push(settingKey);
    }

    _bindRegisterUserDictShortcut() {
        const settingKey = 'shortcut-register-userdict';

        Main.wm.addKeybinding(
            settingKey,
            this._settings,
            Meta.KeyBindingFlags.NONE,
            Shell.ActionMode.ALL,
            () => this._onRegisterUserDictTriggered()
        );

        this._shortcutIds.push(settingKey);
    }

    _unbindAllShortcuts() {
        for (const id of this._shortcutIds) {
            Main.wm.removeKeybinding(id);
        }
        this._shortcutIds = [];
    }

    _onShortcutTriggered(isReverse) {
        if (!this._settings.get_boolean('enable-extension')) return;
        // 변환 결과는 IME 경로(_inputMethod)로만 앱에 넣을 수 있다. 없으면 데몬 호출도 하지 않는다.
        if (!this._inputMethod) {
            unimLog('EXTENSION', 'TypeFIX: IME 경로 없음 — 변환하지 않음');
            Main.notify(_('UNIM TypeFIX'),
                _('실시간 입력기(IME 모드)가 꺼져 있어 변환할 수 없습니다.'));
            return;
        }
        if (this._conversionInProgress) {
            unimLog('EXTENSION', 'TypeFIX: 이미 변환이 진행 중입니다. 무시합니다.');
            return;
        }

        // DBus TypeFix API 사용 (클립보드 미사용)
        // direction: 0=자동, 1=영→한, 2=한→영
        const direction = isReverse ? 2 : 0;

        // gedit/gnome-text-editor 호환: request_surrounding() 먼저 호출
        // 앱이 현재 선택 정보를 포함한 latest surrounding text를 보낼 때까지 대기
        if (this._inputMethod) {
            this._inputMethod.request_surrounding();
            // 앱 응답 대기 후 TypeFix 수행 (vfunc_set_surrounding 응답 시간)
            this._addOneShot(GLib.PRIORITY_DEFAULT, 50, () => {
                this._doTypeFix(direction);
                return GLib.SOURCE_REMOVE;
            });
        } else {
            this._doTypeFix(direction);
        }
    }

    _doTypeFix(direction) {
        this._conversionInProgress = true;
        try {
            const proxy = this._dbusIME?.getImProxy();
            if (!proxy) {
                unimLog('EXTENSION', 'TypeFIX: DBus 연결 없음');
                return;
            }

            // 글로벌 TypeFix 호출 — 선택된 텍스트만 변환
            const result = proxy.call_sync(
                'TypeFix',
                new GLib.Variant('(u)', [direction]),
                Gio.DBusCallFlags.NONE,
                500,
                null
            );

            if (!result) {
                unimLog('EXTENSION', 'TypeFIX: 변환할 텍스트 없음');
                return;
            }

            const [deleteOffset, deleteCount, replacement] = result.deep_unpack();

            if (deleteCount === 0 || !replacement) {
                unimLog('EXTENSION', 'TypeFIX: 변환할 텍스트 없음');
                return;
            }

            unimLog('EXTENSION', `TypeFIX 완료: offset=${deleteOffset}, delete=${deleteCount}, replacementLen=${Array.from(replacement).length}`);  // 평문 금지(HANJA_WORD_SPEC §2.8)

            // 텍스트 치환: 정확한 위치에서 선택 텍스트 삭제 후 대체 텍스트 커밋
            if (this._inputMethod) {
                this._inputMethod.delete_surrounding(deleteOffset, deleteCount);
                this._inputMethod.commitText(replacement);
            }

            this._notifyFeatureResult(
                _('UNIM TypeFIX'),
                _('Conversion complete: %s').format(replacement),
                _('Conversion complete')
            );
        } catch (e) {
            unimError('EXTENSION', `TypeFIX DBus 오류: ${e.message}`);
        } finally {
            this._conversionInProgress = false;
        }
    }

    // ===========================================
    // 사용자 사전 등록 단축키 (역방향 AutoTypeFix whitelist)
    // ===========================================

    _onRegisterUserDictTriggered() {
        if (!this._settings.get_boolean('enable-extension')) return;

        // TypeFix와 동일 패턴: request_surrounding() → 50ms 대기 → DBus 호출.
        if (this._inputMethod) {
            this._inputMethod.request_surrounding();
            this._addOneShot(GLib.PRIORITY_DEFAULT, 50, () => {
                this._doRegisterUserDict();
                return GLib.SOURCE_REMOVE;
            });
        } else {
            this._doRegisterUserDict();
        }
    }

    _doRegisterUserDict() {
        try {
            const proxy = this._dbusIME?.getImProxy();
            if (!proxy) {
                unimLog('EXTENSION', 'UserDict: DBus 연결 없음');
                return;
            }

            // 마지막 포커스 컨텍스트의 선택 영역을 daemon에서 읽어 등록
            const result = proxy.call_sync(
                'RegisterUserDictFromSelection',
                null,
                Gio.DBusCallFlags.NONE,
                500,
                null
            );

            if (!result) {
                unimLog('EXTENSION', 'UserDict: 등록 실패(응답 없음)');
                return;
            }

            const [word] = result.deep_unpack();

            if (!word) {
                const msg = _('Selection is empty, invalid, or already registered.');
                this._notifyFeatureResult(_('UNIM Dictionary'), msg, msg);
                return;
            }

            unimLog('EXTENSION', `UserDict 등록: len=${Array.from(word).length}`);  // 평문 금지(HANJA_WORD_SPEC §2.8)

            this._notifyFeatureResult(
                _('UNIM Dictionary'),
                _("Registered '%s' to the reverse auto-correction dictionary.").format(word),
                _('Registered to the reverse auto-correction dictionary.')
            );
        } catch (e) {
            unimError('EXTENSION', `UserDict DBus 오류: ${e.message}`);
        }
    }
}
