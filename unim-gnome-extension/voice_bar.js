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
 * | 꺼짐(idle) | 막대 숨김 | | |
 *
 * **GNOME Wayland 전용 렌더러**다. X11(GNOME 포함)·다른 Wayland 컴포지터에서는 popup-service
 * (`unim-popup-service/src/popup/voice.rs`)가 같은 시그널로 같은 막대를 그린다 — 한자·이모지
 * 팝업과 같은 분기(POPUP_SPEC §12.3). 모양·글·색을 바꾸면 그쪽도 함께 바꾼다.
 *
 * unim-voice 의 D-Bus 시그널 `org.atit.unim.Voice.{StateChanged, Level, Result, Unrecognized}` 를 구독한다.
 * **포커스를 가져가지 않는다**(reactive: false) — 막대가 포커스를 뺏으면 데몬의 포커스 게이트가
 * 음성 글 커밋을 거부한다. unim-voice 가 죽으면(이름 소실) 막대를 숨긴다.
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

const VOICE_NAME = 'org.atit.unim.Voice';
const VOICE_PATH = '/org/atit/unim/Voice';
const VOICE_IFACE = 'org.atit.unim.Voice';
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
/** 막대에 보일 입력 글 최대 글자 수 */
const RESULT_MAX_CHARS = 28;
/** 애니메이션 틱(ms) */
const TICK_MS = 80;

/** 막대 전체(바탕·동그라미·글) 불투명도 — 뒤의 글이 비쳐 보이게 (기현님 2026-11-30). popup-service 와 같은 값. */
const BAR_OPACITY = Math.round(255 * 0.6);

export class VoiceBar {
    constructor() {
        this._bar = null;
        this._dot = null;
        this._meter = null;
        this._meterBars = [];
        this._title = null;
        this._sub = null;
        this._signalId = 0;
        this._watchId = 0;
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
            reactive: false,
            can_focus: false,
            track_hover: false,
            visible: false,
        });
        this._bar.add_child(this._dot);
        this._bar.add_child(this._meter);
        this._bar.add_child(texts);
        Main.layoutManager.addChrome(this._bar, { affectsStruts: false, trackFullscreen: false });

        this._signalId = Gio.DBus.session.signal_subscribe(
            null, VOICE_IFACE, null, VOICE_PATH, null, Gio.DBusSignalFlags.NONE,
            (_c, _sender, _path, _iface, signal, params) => this._onSignal(signal, params));
        this._watchId = Gio.bus_watch_name(
            Gio.BusType.SESSION, VOICE_NAME, Gio.BusNameWatcherFlags.NONE,
            null, () => this._onState('idle'));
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
        }
    }

    /**
     * 입력 결과를 잠깐 보인다.
     * @param {string} kind - done · refused · unclear
     * @param {string} text - 들어간 글(done 에서만 보인다)
     */
    _showResult(kind, text) {
        this._result = { kind, text };
        if (this._resultId) GLib.source_remove(this._resultId);
        this._resultId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, RESULT_HOLD_MS, () => {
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
            return;
        }

        let look, title, sub, meter;
        if (this._result) {
            const t = this._result.text;
            const short = t.length > RESULT_MAX_CHARS ? `${t.slice(0, RESULT_MAX_CHARS)}…` : t;
            [look, title, sub, meter] = {
                done: ['done', _('입력함 ✓'), short, false],
                refused: ['refused', _('입력 못 함'), _('입력칸을 눌러 주세요'), false],
                unclear: ['unclear', _('못 알아들었어요'), _('다시 말해 주세요'), false],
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

        for (const s of ['loading', 'listening', 'speaking', 'processing', 'done', 'refused', 'unclear'])
            this._bar.remove_style_class_name(`unim-voice-${s}`);
        this._bar.add_style_class_name(`unim-voice-${look}`);
        this._look = look;
        this._dotIcon.icon_name = look === 'done' ? 'object-select-symbolic'
            : look === 'refused' || look === 'unclear' ? 'dialog-warning-symbolic'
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

    _place() {
        const mon = Main.layoutManager.primaryMonitor;
        if (!mon) return;
        const [, natW] = this._bar.get_preferred_width(-1);
        const [, natH] = this._bar.get_preferred_height(natW);
        this._bar.set_position(
            Math.round(mon.x + (mon.width - natW) / 2),
            Math.round(mon.y + mon.height - natH - BOTTOM_MARGIN));
    }

    disable() {
        this._stopTick();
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
        if (this._bar) {
            Main.layoutManager.removeChrome(this._bar);
            this._bar.destroy();
            this._bar = null;
            this._meterBars = [];
        }
    }
}
