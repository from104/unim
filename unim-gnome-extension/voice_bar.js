/**
 * UNIM 음성 입력 막대
 *
 * 화면 아래 가운데에 작은 마이크 막대를 띄워 음성 입력 상태(준비 중·듣는 중·인식 중)를 보인다
 * — Windows 음성 입력(Win+H) 막대를 따른다(voice-input-plan.md §5).
 *
 * unim-voice 의 D-Bus 시그널 `org.atit.unim.Voice.StateChanged(state)` 를 구독한다.
 * **포커스를 가져가지 않는다**(reactive: false) — 막대가 포커스를 뺏으면 데몬의 포커스 게이트가
 * 음성 글 커밋을 거부한다. unim-voice 가 죽으면(이름 소실) 막대를 숨긴다.
 *
 * @module voice_bar
 */

import St from 'gi://St';
import Gio from 'gi://Gio';
import Clutter from 'gi://Clutter';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import { gettext as _ } from 'resource:///org/gnome/shell/extensions/extension.js';
import { unimLog } from './logging.js';

const VOICE_NAME = 'org.atit.unim.Voice';
const VOICE_PATH = '/org/atit/unim/Voice';
const VOICE_IFACE = 'org.atit.unim.Voice';
/** 화면 아래 가장자리에서 띄울 거리(px) */
const BOTTOM_MARGIN = 64;

export class VoiceBar {
    constructor() {
        this._bar = null;
        this._label = null;
        this._signalId = 0;
        this._watchId = 0;
    }

    enable() {
        this._label = new St.Label({
            style_class: 'unim-voice-bar-label',
            y_align: Clutter.ActorAlign.CENTER,
        });
        const icon = new St.Icon({
            icon_name: 'audio-input-microphone-symbolic',
            style_class: 'unim-voice-bar-icon',
        });
        this._bar = new St.BoxLayout({
            style_class: 'unim-voice-bar',
            reactive: false,
            can_focus: false,
            track_hover: false,
            visible: false,
        });
        this._bar.add_child(icon);
        this._bar.add_child(this._label);
        Main.layoutManager.addChrome(this._bar, { affectsStruts: false, trackFullscreen: false });

        const bus = Gio.DBus.session;
        this._signalId = bus.signal_subscribe(
            null, VOICE_IFACE, 'StateChanged', VOICE_PATH, null, Gio.DBusSignalFlags.NONE,
            (_c, _sender, _path, _iface, _signal, params) => {
                const [state] = params.deep_unpack();
                this._onState(state);
            });
        this._watchId = Gio.bus_watch_name(
            Gio.BusType.SESSION, VOICE_NAME, Gio.BusNameWatcherFlags.NONE,
            null, () => this._onState('idle'));
        unimLog('VOICE', '음성 막대 초기화');
    }

    /** @param {string} state - loading · idle · listening · processing */
    _onState(state) {
        if (!this._bar) return;
        unimLog('VOICE', `음성 막대 상태 ${state}`);
        const text = {
            loading: _('음성 입력 준비 중…'),
            listening: _('듣는 중…'),
            processing: _('인식 중…'),
        }[state];
        if (!text) {
            this._bar.hide();
            return;
        }
        this._label.set_text(text);
        this._bar.show();
        this._place();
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
            this._label = null;
        }
    }
}
