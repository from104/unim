/**
 * 음성 막대가 쓰는 데몬 설정(D-Bus `org.atit.unim.InputMethod` GetConfig/SetConfig)과
 * 음성 서비스 Toggle 호출. 전부 **비동기**(call_sync 는 셸 메인 스레드를 붙잡는다).
 * 설정 파일을 직접 쓰지 않는다 — 데몬이 손상으로 보고 초기화할 수 있다.
 *
 * @module voice_settings
 */

import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import { unimLog, unimError } from './logging.js';

const IM_NAME = 'org.atit.unim.InputMethod';
const IM_PATH = '/org/atit/unim/InputMethod';
const IM_IFACE = 'org.atit.unim.InputMethod';
const VOICE_NAME = 'org.atit.unim.Voice';
const VOICE_PATH = '/org/atit/unim/Voice';
const VOICE_IFACE = 'org.atit.unim.Voice';

/** 막대가 다루는 설정 키 (데몬 키 → 기본값). */
const KEYS = {
    voice_bar_visible: 'true',
    voice_beep: 'true',
    voice_microphone: '',
    voice_backend: 'auto',
};

/** ConfigChangedJson 의 engine.voice 필드 → 데몬 키. */
const JSON_FIELDS = [
    ['voice_bar_visible', 'bar_visible'],
    ['voice_beep', 'beep'],
    ['voice_microphone', 'microphone'],
    ['voice_backend', 'backend'],
];

/** 음성 켜기/끄기. 서비스가 없으면 D-Bus 활성화로 뜬다. */
export function voiceToggle() {
    Gio.DBus.session.call(VOICE_NAME, VOICE_PATH, VOICE_IFACE, 'Toggle', null, null,
        Gio.DBusCallFlags.NONE, 5000, null, (conn, res) => {
            try {
                conn.call_finish(res);
            } catch (e) {
                unimError('VOICE', `Toggle 실패: ${e.message}`);
            }
        });
}

/**
 * unim-voice 를 D-Bus 로 띄울 수 있는지(꾸러미가 깔려 있는지) 묻는다. 깨우지 않는다.
 * @param {function(boolean)} done - 묻지 못하면 참을 준다(있는데 숨기는 쪽이 더 나쁘다)
 */
export function queryVoiceActivatable(done) {
    Gio.DBus.session.call('org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus',
        'ListActivatableNames', null, GLib.VariantType.new('(as)'),
        Gio.DBusCallFlags.NONE, 3000, null, (conn, res) => {
            let found = true;
            try {
                [found] = conn.call_finish(res).deep_unpack().map((names) => names.includes(VOICE_NAME));
            } catch (e) {
                unimLog('VOICE', `ListActivatableNames 실패: ${e.message}`);
            }
            done(found);
        });
}

export class VoiceSettings {
    /** @param {function()} onChanged - 값이 바뀌었을 때(읽기·신호) */
    constructor(onChanged) {
        this._onChanged = onChanged;
        this.values = { ...KEYS };
        this._sigId = 0;
        this._jsonSigId = 0;
        this._watchId = 0;
        this._destroyed = false;
    }

    get barVisible() { return this.values.voice_bar_visible !== 'false'; }
    get beep() { return this.values.voice_beep !== 'false'; }
    get microphone() { return this.values.voice_microphone; }
    get backend() { return this.values.voice_backend; }

    start() {
        this._sigId = Gio.DBus.session.signal_subscribe(
            IM_NAME, IM_IFACE, 'ConfigChanged', IM_PATH, null, Gio.DBusSignalFlags.NONE,
            (_c, _s, _p, _i, _sig, params) => {
                const [key, value] = params.deep_unpack();
                if (key in KEYS) {
                    this.values[key] = value;
                    this._onChanged();
                }
            });
        // 설정 앱(GTK·Slint)은 SetConfigJson → ConfigChangedJson(전체 config) 만 보낸다.
        this._jsonSigId = Gio.DBus.session.signal_subscribe(
            IM_NAME, IM_IFACE, 'ConfigChangedJson', IM_PATH, null, Gio.DBusSignalFlags.NONE,
            (_c, _s, _p, _i, _sig, params) => {
                let voice;
                try {
                    voice = JSON.parse(params.deep_unpack()[0])?.engine?.voice;
                } catch (_e) {
                    return;
                }
                if (!voice) return;
                let changed = false;
                for (const [key, field] of JSON_FIELDS) {
                    const v = voice[field];
                    if (v === undefined || v === null) continue;
                    const str = String(v);
                    if (this.values[key] !== str) {
                        this.values[key] = str;
                        changed = true;
                    }
                }
                if (changed) this._onChanged();
            });
        // 데몬이 뜨거나 다시 뜨면 한 번 읽는다(로그인 직후엔 아직 없을 수 있다).
        this._watchId = Gio.bus_watch_name(Gio.BusType.SESSION, IM_NAME, Gio.BusNameWatcherFlags.NONE,
            () => this.refresh(), null);
    }

    /** 네 키를 다시 읽는다. 실패한 키는 이전 값을 유지한다. */
    refresh() {
        let pending = Object.keys(KEYS).length;
        for (const key of Object.keys(KEYS)) {
            Gio.DBus.session.call(IM_NAME, IM_PATH, IM_IFACE, 'GetConfig',
                new GLib.Variant('(s)', [key]), GLib.VariantType.new('(s)'),
                Gio.DBusCallFlags.NONE, 3000, null, (conn, res) => {
                    try {
                        const [v] = conn.call_finish(res).deep_unpack();
                        this.values[key] = v;
                    } catch (e) {
                        unimLog('VOICE', `GetConfig(${key}) 실패: ${e.message}`);
                    }
                    if (--pending === 0 && !this._destroyed)
                        this._onChanged();
                });
        }
    }

    /** 설정을 쓴다(낙관적으로 먼저 반영 — 실패하면 다시 읽어 되돌린다). */
    set(key, value) {
        this.values[key] = value;
        Gio.DBus.session.call(IM_NAME, IM_PATH, IM_IFACE, 'SetConfig',
            new GLib.Variant('(ss)', [key, value]), null,
            Gio.DBusCallFlags.NONE, 3000, null, (conn, res) => {
                try {
                    conn.call_finish(res);
                } catch (e) {
                    unimError('VOICE', `SetConfig(${key}) 실패: ${e.message}`);
                    if (!this._destroyed) this.refresh();
                }
            });
    }

    destroy() {
        this._destroyed = true;
        if (this._sigId) Gio.DBus.session.signal_unsubscribe(this._sigId);
        if (this._jsonSigId) Gio.DBus.session.signal_unsubscribe(this._jsonSigId);
        if (this._watchId) Gio.bus_unwatch_name(this._watchId);
        this._sigId = this._jsonSigId = this._watchId = 0;
    }
}
