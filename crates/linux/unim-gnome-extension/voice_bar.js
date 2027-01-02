/**
 * UNIM 음성 입력 막대
 *
 * 화면 아래 가운데에 음성 입력 상태를 크게 보인다 — Windows 음성 입력(Win+H) 막대를 따르되,
 * 한눈에 알 수 있게 상태마다 색·글·움직임을 다르게 한다(기현님 실사용 피드백 2026-11-25).
 *
 * | 상태 | 동그라미 | 소리 막대 | 글 |
 * |---|---|---|---|
 * | 준비 중(loading) | 회색, 깜빡임 | 숨김 | 준비 중 |
 * | 듣는 중·조용함 | 파랑 | 낮게 출렁 | 말씀하세요 |
 * | 듣는 중·말함 | 빨강, 커졌다 작아짐 | 소리 크기대로 | 듣는 중 |
 * | 인식 중(processing) | 노랑 | 물결 | 인식 중 |
 * | 입력함(Result true) | 초록 | 숨김 | 입력함 + 들어간 글 (잠깐) |
 * | 입력 못 함(Result false) | 주황 | 숨김 | 입력칸을 눌러 주세요 (잠깐) |
 * | 못 알아들음(Unrecognized) | 주황 | 숨김 | 다시 말해 주세요 (잠깐) |
 * | 모델 없음(ModelMissing) | 주황 | 숨김 | 눌러서 설정에서 받기 (6초, 누르면 설정 앱) |
 * | 꺼짐(idle) | 막대 숨김 | | |
 *
 * **GNOME Wayland 전용 렌더러**다. X11(GNOME 포함)·다른 Wayland 컴포지터에서는 popup-service
 * (`crates/linux/unim-popup-service/src/popup/voice.rs`)가 같은 시그널로 같은 막대를 그린다 — 한자·이모지
 * 팝업과 같은 분기(POPUP_SPEC §12.3). 모양·글·색을 바꾸면 그쪽도 함께 바꾼다.
 *
 * unim-voice 의 D-Bus 시그널 `org.atit.unim.Voice.{StateChanged, Level, Result, Unrecognized, ModelMissing}` 를 구독한다.
 * 작은 막대(마이크+톱니)는 unim-voice 가 설치돼 있으면 idle 때 늘 떠 있고, 그 밖 상태에선 큰 막대가 같은 중심에서 커진다.
 * 끌어서 옮기면 중심 좌표를 gsettings(voice-bar-x/y)에 기억한다.
 * **키 포커스를 가져가지 않는다**(can_focus false·key focus 불변·stage grab 없음 — 누른 동안 global.get_pointer() 폴링으로 끌기·뗌을 판단) — 막대가 포커스를
 * 뺏으면 데몬의 포커스 게이트가 음성 글 커밋을 거부한다. unim-voice 가 죽으면(이름 소실) 막대를 숨긴다.
 *
 * @module voice_bar
 */

import St from 'gi://St';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Clutter from 'gi://Clutter';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import { gettext as _ } from 'resource:///org/gnome/shell/extensions/extension.js';
import { unimLog } from './logging.js';
import { attachPointer, cancelPointerGesture } from './voice_pointer.js';
import { VoiceSettings, voiceToggle, queryVoiceActivatable } from './voice_settings.js';
import { VoicePanel } from './voice_panel.js';

const VOICE_NAME = 'org.atit.unim.Voice';
const VOICE_PATH = '/org/atit/unim/Voice';
const VOICE_IFACE = 'org.atit.unim.Voice';
// 데몬 — 받아쓴 글을 넣을 칸이 있는지(InputTargetReady·InputTargetChanged)를 여기서 받는다.
const IM_NAME = 'org.atit.unim.InputMethod';
const IM_PATH = '/org/atit/unim/InputMethod';
const IM_IFACE = 'org.atit.unim.InputMethod';
/** 화면 아래 가장자리에서 띄울 거리(px) */
const BOTTOM_MARGIN = 72;
/** 소리 막대 개수·크기(px) */
const METER_BARS = 7;
const METER_MIN = 4;
const METER_MAX = 36;
/** 가운데가 높은 모양 — 소리 크기에 곱한다 */
const METER_SHAPE = [0.45, 0.7, 0.9, 1.0, 0.9, 0.7, 0.45];
/** 입력함·입력 못 함 표시를 유지할 시간(ms) */
const RESULT_HOLD_MS = 1800;
// 모델 없음 안내는 읽고 누를 틈을 더 준다
const NOMODEL_HOLD_MS = 6000;
/** 막대에 보일 입력 글 최대 글자 수 */
const RESULT_MAX_CHARS = 28;
/** 애니메이션 틱(ms) */
const TICK_MS = 80;

/** 작은 막대 버튼 지름(px) — 기현님 발 마우스용 48 이상 */
const MINI_BTN = 48;

/** 막대 전체(바탕·동그라미·글) 불투명도 — 뒤의 글이 비쳐 보이게 (기현님 2026-11-30). popup-service 와 같은 값. */
const BAR_OPACITY = Math.round(255 * 0.6);

export class VoiceBar {
    /** @param {Gio.Settings} [settings] - 확장 gsettings (voice-bar-x/y 에 위치를 기억) */
    constructor(settings = null) {
        this._gsettings = settings;
        this._settingsLoaded = false;
        this._mini = null;
        this._miniMic = null;
        this._gear = null;
        this._vs = null;
        this._panel = null;
        this._monId = 0;
        /** 막대 중심 좌표(스테이지). null 이면 화면 아래 가운데 기본 위치 */
        this._cx = null;
        this._cy = null;
        this._dragStart = null;
        this._bar = null;
        this._dot = null;
        this._meter = null;
        this._meterBars = [];
        this._title = null;
        this._sub = null;
        this._signalId = 0;
        this._watchId = 0;
        this._activatableSigId = 0;
        this._voiceFacts = { running: false, activatable: false };
        this._installed = false;
        this._targetSigId = 0;
        this._imWatchId = 0;
        /** 받아쓴 글을 넣을 칸이 있는가 — 거짓이면 작은 막대 마이크를 사선·붉은색으로 그리고 켜지 않는다.
         *  데몬이 알려 주기 전(옛 데몬 포함)에는 참으로 둔다. */
        this._targetReady = true;
        this._tickId = 0;
        this._resultId = 0;
        this._phase = 0;
        /** unim-voice 상태: loading · idle · listening · processing */
        this._state = 'idle';
        this._speaking = false;
        this._level = 0;
        /** 입력 결과 표시 중이면 {text, committed} */
        this._result = null;
    }

    enable() {
        this._dot = new St.Widget({ style_class: 'unim-voice-dot' });
        const dotIcon = new St.Icon({
            icon_name: 'audio-input-microphone-symbolic',
            style_class: 'unim-voice-dot-icon',
        });
        this._dot.layout_manager = new Clutter.BinLayout();
        this._dot.add_child(dotIcon);
        this._dotIcon = dotIcon;

        this._meter = new St.BoxLayout({ style_class: 'unim-voice-meter', y_align: Clutter.ActorAlign.CENTER });
        for (let i = 0; i < METER_BARS; i++) {
            const b = new St.Widget({
                style_class: 'unim-voice-meter-bar',
                y_align: Clutter.ActorAlign.CENTER,
                height: METER_MIN,
            });
            this._meter.add_child(b);
            this._meterBars.push(b);
        }

        this._title = new St.Label({ style_class: 'unim-voice-title' });
        this._sub = new St.Label({ style_class: 'unim-voice-sub' });
        const texts = new St.BoxLayout({ vertical: true, y_align: Clutter.ActorAlign.CENTER });
        texts.add_child(this._title);
        texts.add_child(this._sub);

        this._bar = new St.BoxLayout({
            style_class: 'unim-voice-bar',
            opacity: BAR_OPACITY,
            reactive: true,     // 눌러서 끄기·끌기 — 키 포커스는 가져가지 않는다(can_focus false·grab 없음)
            can_focus: false,
            track_hover: false,
            visible: false,
        });
        this._bar.add_child(this._dot);
        this._bar.add_child(this._meter);
        this._bar.add_child(texts);
        Main.layoutManager.addChrome(this._bar, { affectsStruts: false, trackFullscreen: false });
        attachPointer(this._bar, { onClick: () => this._onBarClick(), ...this._dragHandlers(() => this._bar) });

        this._loadPosition();
        this._buildMini();
        this._monId = Main.layoutManager.connect('monitors-changed', () => this._place());
        this._vs = new VoiceSettings(() => this._onSettings());
        this._panel = new VoicePanel(this._vs);
        this._panel.setAnchor(this._mini, this._gear);
        this._vs.start();
        this._vs.refresh();

        this._signalId = Gio.DBus.session.signal_subscribe(
            null, VOICE_IFACE, null, VOICE_PATH, null, Gio.DBusSignalFlags.NONE,
            (_c, _sender, _path, _iface, signal, params) => this._onSignal(signal, params));
        this._watchId = Gio.bus_watch_name(
            Gio.BusType.SESSION, VOICE_NAME, Gio.BusNameWatcherFlags.NONE,
            () => this._setInstalled({ running: true }),
            () => {
                this._onState('idle');
                this._setInstalled({ running: false });
            });
        // 꾸러미를 깔거나 지우면 버스가 알린다(지원하지 않는 버스면 다음 로그인 때 바뀐다).
        this._activatableSigId = Gio.DBus.session.signal_subscribe(
            'org.freedesktop.DBus', 'org.freedesktop.DBus', 'ActivatableServicesChanged',
            '/org/freedesktop/DBus', null, Gio.DBusSignalFlags.NONE, () => this._checkInstalled());
        this._checkInstalled();
        this._targetSigId = Gio.DBus.session.signal_subscribe(
            null, IM_IFACE, 'InputTargetChanged', IM_PATH, null, Gio.DBusSignalFlags.NONE,
            (_c, _sender, _path, _iface, _signal, params) => this._setTargetReady(params.deep_unpack()[0]));
        // 데몬이 (다시) 뜨면 현재 값을 읽는다. 사라지면 막지 않는다.
        this._imWatchId = Gio.bus_watch_name(
            Gio.BusType.SESSION, IM_NAME, Gio.BusNameWatcherFlags.NONE,
            () => this._queryTarget(), () => this._setTargetReady(true));
        unimLog('VOICE', '음성 막대 초기화');
    }

    _onSignal(signal, params) {
        if (signal === 'StateChanged') {
            const [state] = params.deep_unpack();
            this._onState(state);
        } else if (signal === 'Level') {
            const [level, speaking] = params.deep_unpack();
            this._level = level;
            if (speaking !== this._speaking) {
                this._speaking = speaking;
                this._render();
            }
        } else if (signal === 'Result') {
            const [text, committed] = params.deep_unpack();
            unimLog('VOICE', `음성 막대 결과 ${committed ? '입력함' : '입력 못 함'} (${text.length}자)`);
            this._showResult(committed ? 'done' : 'refused', text);
        } else if (signal === 'Unrecognized') {
            unimLog('VOICE', '음성 막대 결과 못 알아들음');
            this._showResult('unclear', '');
        } else if (signal === 'ModelMissing') {
            unimLog('VOICE', '음성 막대 결과 음성 모델 없음');
            this._showResult('nomodel', '');
        }
    }

    /** 데몬에서 넣을 칸 유무를 한 번 읽는다(옛 데몬이라 메서드가 없으면 참으로 둔다). */
    _queryTarget() {
        Gio.DBus.session.call(
            IM_NAME, IM_PATH, IM_IFACE, 'InputTargetReady', null, new GLib.VariantType('(b)'),
            Gio.DBusCallFlags.NONE, 1000, null, (conn, res) => {
                let ready = true;
                try {
                    [ready] = conn.call_finish(res).deep_unpack();
                } catch (_e) {
                    // 옛 데몬 — 표시하지 않는다.
                }
                this._setTargetReady(ready);
            });
    }

    /** @param {boolean} ready - 받아쓴 글을 넣을 칸이 있는가 */
    _setTargetReady(ready) {
        if (ready === this._targetReady) return;
        this._targetReady = ready;
        unimLog('VOICE', `음성 막대 넣을 칸 ${ready ? '있음' : '없음'}`);
        this._renderMiniMic();
    }

    /** 작은 막대 마이크 모양: 넣을 칸이 없으면 사선 그은 마이크·붉은색(색만으로 알리지 않는다). */
    _renderMiniMic() {
        if (!this._mini || !this._miniMic) return;
        this._miniMicIcon.icon_name = this._targetReady
            ? 'audio-input-microphone-symbolic' : 'microphone-disabled-symbolic';
        if (this._targetReady) this._miniMic.remove_style_class_name('unim-voice-mini-blocked');
        else this._miniMic.add_style_class_name('unim-voice-mini-blocked');
    }

    /** 작은 막대 마이크 클릭 — 작은 막대는 꺼져 있을 때만 보이니 늘 켜기다. 넣을 칸이 없으면 켜지 않고 알린다. */
    _onMiniMicClick() {
        if (!this._targetReady) {
            unimLog('VOICE', '음성 막대 넣을 칸 없이 마이크 누름 — 켜지 않음');
            this._showResult('notarget', '');
            return;
        }
        voiceToggle();
    }

    /** 큰 막대 클릭 — 모델 없음 안내가 떠 있으면 설정 앱을 열고 막대를 접는다, 아니면 켜고 끈다. */
    _onBarClick() {
        if (this._result?.kind !== 'nomodel') {
            // 꺼진 채 결과만 보이는 중이면 이 누름은 켜기다 — 넣을 칸이 없으면 켜지 않는다.
            if (this._state === 'idle') this._onMiniMicClick();
            else voiceToggle();
            return;
        }
        this._openSettings();
        if (this._resultId) {
            GLib.source_remove(this._resultId);
            this._resultId = 0;
        }
        this._result = null;
        this._render();
    }

    /** UNIM 설정 앱을 띄운다(indicator.js 와 같은 방식). */
    _openSettings() {
        try {
            GLib.spawn_async(null, ['unim-settings'], null, GLib.SpawnFlags.SEARCH_PATH, null);
        } catch (e) {
            unimLog('VOICE', `unim-settings 실행 실패: ${e.message}`);
        }
    }

    /**
     * 입력 결과를 잠깐 보인다.
     * @param {string} kind - done · refused · unclear · nomodel · notarget
     * @param {string} text - 들어간 글(done 에서만 보인다)
     */
    _showResult(kind, text) {
        this._result = { kind, text };
        if (this._resultId) GLib.source_remove(this._resultId);
        this._resultId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, kind === 'nomodel' ? NOMODEL_HOLD_MS : RESULT_HOLD_MS, () => {
            this._resultId = 0;
            this._result = null;
            this._render();
            return GLib.SOURCE_REMOVE;
        });
        this._render();
    }

    /** @param {string} state - loading · idle · listening · processing */
    _onState(state) {
        if (!this._bar) return;
        unimLog('VOICE', `음성 막대 상태 ${state}`);
        this._state = state;
        if (state !== 'listening') this._speaking = false;
        this._render();
    }

    /** 지금 상태로 막대를 다시 그린다. */
    _render() {
        if (!this._bar) return;
        // 꺼짐: 마지막 입력 결과를 보이던 중이면 그것만 마저 보이고 숨긴다.
        if (this._state === 'idle' && !this._result) {
            this._bar.hide();
            this._stopTick();
            this._renderMini();
            return;
        }
        // 듣는 동안은 큰 막대가 작은 막대 자리에서 커진다.
        this._mini?.hide();
        this._panel?.close();

        let look, title, sub, meter;
        if (this._result) {
            const t = this._result.text;
            const short = t.length > RESULT_MAX_CHARS ? `${t.slice(0, RESULT_MAX_CHARS)}…` : t;
            [look, title, sub, meter] = {
                done: ['done', _('입력함 ✓'), short, false],
                refused: ['refused', _('입력 못 함'), _('입력칸을 눌러 주세요'), false],
                notarget: ['refused', _('입력할 칸이 없어요'), _('입력칸을 먼저 눌러 주세요'), false],
                unclear: ['unclear', _('못 알아들었어요'), _('다시 말해 주세요'), false],
                nomodel: ['nomodel', _('음성 모델이 없어요'), _('눌러서 설정에서 받기'), false],
            }[this._result.kind];
        } else if (this._state === 'loading') {
            [look, title, sub, meter] = ['loading', _('준비 중'), _('음성 모델을 올리고 있어요'), false];
        } else if (this._state === 'processing') {
            [look, title, sub, meter] = ['processing', _('인식 중'), _('글로 바꾸고 있어요'), true];
        } else if (this._speaking) {
            [look, title, sub, meter] = ['speaking', _('듣는 중'), _('말을 멈추면 입력해요'), true];
        } else {
            [look, title, sub, meter] = ['listening', _('말씀하세요'), _('듣고 있어요'), true];
        }

        for (const s of ['loading', 'listening', 'speaking', 'processing', 'done', 'refused', 'unclear', 'nomodel'])
            this._bar.remove_style_class_name(`unim-voice-${s}`);
        this._bar.add_style_class_name(`unim-voice-${look}`);
        this._look = look;
        this._dotIcon.icon_name = look === 'done' ? 'object-select-symbolic'
            : look === 'refused' || look === 'unclear' || look === 'nomodel' ? 'dialog-warning-symbolic'
                : 'audio-input-microphone-symbolic';
        this._title.set_text(title);
        this._sub.set_text(sub);
        this._meter.visible = meter;

        this._bar.show();
        this._place();
        this._startTick();
    }

    _startTick() {
        if (this._tickId) return;
        this._tickId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, TICK_MS, () => {
            this._tick();
            return GLib.SOURCE_CONTINUE;
        });
    }

    _stopTick() {
        if (this._tickId) {
            GLib.source_remove(this._tickId);
            this._tickId = 0;
        }
    }

    /** 움직임: 소리 막대 높이, 동그라미 크기·투명도. */
    _tick() {
        if (!this._bar?.visible) return;
        this._phase += 1;
        const p = this._phase;
        const animate = St.Settings.get().enable_animations;

        if (this._meter.visible) {
            this._meterBars.forEach((b, i) => {
                let h;
                if (this._look === 'processing') {
                    // 물결 — 가운데서 바깥으로 흐른다.
                    h = METER_MIN + (Math.sin(p * 0.5 - Math.abs(i - 3) * 0.9) + 1) / 2 * (METER_MAX * 0.55);
                } else {
                    // 소리 크기대로, 막대마다 살짝 다르게 출렁인다(조용해도 숨 쉬듯).
                    const jitter = 0.75 + 0.25 * Math.sin(p * 0.9 + i * 1.7);
                    const floor = 0.08 + 0.04 * Math.sin(p * 0.35 + i);
                    const lv = Math.max(this._level, floor);
                    h = METER_MIN + lv * METER_SHAPE[i] * jitter * (METER_MAX - METER_MIN);
                }
                b.height = Math.round(animate ? h : METER_MIN + (METER_MAX - METER_MIN) * 0.3 * METER_SHAPE[i]);
            });
        }

        // 동그라미: 말할 땐 소리 따라 커지고, 준비 중엔 깜빡인다.
        if (!animate) {
            this._dot.set_scale(1, 1);
            this._dot.opacity = 255;
        } else if (this._look === 'speaking') {
            const s = 1 + Math.min(this._level, 1) * 0.22;
            this._dot.set_pivot_point(0.5, 0.5);
            this._dot.set_scale(s, s);
            this._dot.opacity = 255;
        } else if (this._look === 'loading') {
            this._dot.set_scale(1, 1);
            this._dot.opacity = 140 + Math.round(115 * (Math.sin(p * 0.3) + 1) / 2);
        } else {
            this._dot.set_scale(1, 1);
            this._dot.opacity = 255;
        }
    }

    // ── 작은 막대 · 위치 ────────────────────────────────────────────────

    _buildMini() {
        const mkBtn = (cls, icon) => {
            const b = new St.Widget({
                style_class: `unim-voice-mini-btn ${cls}`, reactive: true, can_focus: false, track_hover: true,
                layout_manager: new Clutter.BinLayout(),
            });
            const i = new St.Icon({ icon_name: icon, style_class: 'unim-voice-mini-icon' });
            b.add_child(i);
            return [b, i];
        };
        [this._miniMic, this._miniMicIcon] = mkBtn('unim-voice-mini-mic', 'audio-input-microphone-symbolic');
        [this._gear] = mkBtn('unim-voice-mini-gear', 'emblem-system-symbolic');
        this._mini = new St.BoxLayout({
            style_class: 'unim-voice-mini', opacity: BAR_OPACITY, reactive: true,
            can_focus: false, track_hover: false, visible: false,
        });
        this._mini.add_child(this._miniMic);
        this._mini.add_child(this._gear);
        Main.layoutManager.addChrome(this._mini, { affectsStruts: false, trackFullscreen: false });

        const drag = () => this._dragHandlers(() => this._mini);
        attachPointer(this._miniMic, { onClick: () => this._onMiniMicClick(), ...drag() });
        this._renderMiniMic();
        attachPointer(this._gear, { onClick: () => this._panel?.toggle(), ...drag() });
        attachPointer(this._mini, drag());
    }

    /** 설정을 읽었거나 바뀌었을 때. */
    _onSettings() {
        this._settingsLoaded = true;
        this._panel?.onSettingsChanged();
        if (this._bar && this._state === 'idle' && !this._result) this._renderMini();
    }

    _checkInstalled() {
        queryVoiceActivatable((activatable) => this._setInstalled({ activatable }));
    }

    /** unim-voice 가 떠 있지도, 띄울 수도 없으면 작은 막대를 띄우지 않는다 — 눌러도 켤 것이 없다. */
    _setInstalled(change) {
        if (!this._bar) return;
        Object.assign(this._voiceFacts, change);
        const installed = this._voiceFacts.running || this._voiceFacts.activatable;
        if (this._installed === installed) return;
        this._installed = installed;
        unimLog('VOICE', `unim-voice 설치됨=${installed}`);
        if (this._state === 'idle' && !this._result) this._renderMini();
    }

    /** 꺼짐 상태의 작은 막대: unim-voice 가 있고, bar_visible 이 참이고, 설정을 읽은 뒤에만 보인다. */
    _renderMini() {
        if (!this._mini) return;
        if (this._installed && this._settingsLoaded && this._vs.barVisible) {
            this._mini.show();
            this._place();
        } else {
            this._mini.hide();
            this._panel?.close();
        }
    }

    _loadPosition() {
        try {
            const x = this._gsettings?.get_int('voice-bar-x') ?? -1;
            const y = this._gsettings?.get_int('voice-bar-y') ?? -1;
            if (x >= 0 && y >= 0) {
                this._cx = x;
                this._cy = y;
            }
        } catch (e) {
            unimLog('VOICE', `막대 위치 읽기 실패: ${e.message}`);
        }
    }

    _savePosition() {
        try {
            this._gsettings?.set_int('voice-bar-x', Math.round(this._cx));
            this._gsettings?.set_int('voice-bar-y', Math.round(this._cy));
        } catch (e) {
            unimLog('VOICE', `막대 위치 저장 실패: ${e.message}`);
        }
    }

    /** 점이 속한 모니터(없으면 기본 모니터). */
    _monitorAt(x, y) {
        const lm = Main.layoutManager;
        return lm.monitors.find(m => x >= m.x && x < m.x + m.width && y >= m.y && y < m.y + m.height)
            ?? lm.primaryMonitor;
    }

    /** 기본 중심: 기본 모니터 아래 가운데, 작은 막대 높이 기준. */
    _defaultCenter() {
        const mon = Main.layoutManager.primaryMonitor;
        const [, h] = this._mini.get_preferred_height(-1);
        return [mon.x + mon.width / 2, mon.y + mon.height - BOTTOM_MARGIN - h / 2];
    }

    /** 중심 (cx,cy) 에 크기 (w,h) 를 놓았을 때 화면 안에 들어오도록 당긴 중심. */
    _clampCenter(cx, cy, w, h) {
        const mon = this._monitorAt(cx, cy);
        if (!mon) return [cx, cy];
        return [
            Math.min(Math.max(cx, mon.x + w / 2), mon.x + mon.width - w / 2),
            Math.min(Math.max(cy, mon.y + h / 2), mon.y + mon.height - h / 2),
        ];
    }

    _placeActor(actor) {
        const [, w] = actor.get_preferred_width(-1);
        const [, h] = actor.get_preferred_height(w);
        const [cx0, cy0] = this._cx === null ? this._defaultCenter() : [this._cx, this._cy];
        const [cx, cy] = this._clampCenter(cx0, cy0, w, h);
        actor.set_position(Math.round(cx - w / 2), Math.round(cy - h / 2));
    }

    /** 보이는 막대(작은 것·큰 것)를 중심 기준으로 놓는다. */
    _place() {
        if (!Main.layoutManager.primaryMonitor) return;
        if (this._mini?.visible) this._placeActor(this._mini);
        if (this._bar?.visible) this._placeActor(this._bar);
        if (this._panel?.isOpen) this._panel.place();
    }

    /** 끌기 처리 — 큰·작은 막대 공용. 임계값 미만은 attachPointer 가 클릭으로 처리한다. */
    _dragHandlers(getActor) {
        return {
            onDragStart: () => {
                const a = getActor();
                const [x, y] = a.get_transformed_position();
                const [w, h] = a.get_transformed_size();
                this._dragStart = [x + w / 2, y + h / 2];
                this._panel?.close();
            },
            onDrag: (x, y, sx, sy) => {
                if (!this._dragStart) return;
                this._cx = this._dragStart[0] + (x - sx);
                this._cy = this._dragStart[1] + (y - sy);
                this._place();
            },
            onDragEnd: () => {
                if (this._cx === null) return;
                // 저장할 중심은 작은 막대 크기로 화면 안에 당긴 값(큰 막대에서 끌어도 같은 자리).
                const [, mw] = this._mini.get_preferred_width(-1);
                const [, mh] = this._mini.get_preferred_height(mw);
                [this._cx, this._cy] = this._clampCenter(this._cx, this._cy, mw, mh);
                this._dragStart = null;
                this._place();
                this._savePosition();
                unimLog('VOICE', `막대 위치 저장 (${Math.round(this._cx)},${Math.round(this._cy)})`);
            },
        };
    }

    disable() {
        cancelPointerGesture();
        this._stopTick();
        if (this._monId) {
            Main.layoutManager.disconnect(this._monId);
            this._monId = 0;
        }
        this._panel?.destroy();
        this._panel = null;
        this._vs?.destroy();
        this._vs = null;
        if (this._mini) {
            Main.layoutManager.removeChrome(this._mini);
            this._mini.destroy();
            this._mini = null;
            this._miniMic = null;
            this._miniMicIcon = null;
        }
        if (this._resultId) {
            GLib.source_remove(this._resultId);
            this._resultId = 0;
        }
        if (this._signalId) {
            Gio.DBus.session.signal_unsubscribe(this._signalId);
            this._signalId = 0;
        }
        if (this._watchId) {
            Gio.bus_unwatch_name(this._watchId);
            this._watchId = 0;
        }
        if (this._activatableSigId) {
            Gio.DBus.session.signal_unsubscribe(this._activatableSigId);
            this._activatableSigId = 0;
        }
        this._voiceFacts = { running: false, activatable: false };
        this._installed = false;
        if (this._targetSigId) {
            Gio.DBus.session.signal_unsubscribe(this._targetSigId);
            this._targetSigId = 0;
        }
        if (this._imWatchId) {
            Gio.bus_unwatch_name(this._imWatchId);
            this._imWatchId = 0;
        }
        if (this._bar) {
            Main.layoutManager.removeChrome(this._bar);
            this._bar.destroy();
            this._bar = null;
            this._meterBars = [];
        }
    }
}
