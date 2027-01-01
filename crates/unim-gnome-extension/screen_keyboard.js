/**
 * 화면 키보드(`unim-osk`) 연결.
 *
 * GNOME Wayland 에서는 앱이 다른 앱에 글쇠를 넣을 길이 없어, 확장이 `unim-osk` 를 띄우고 그 표준
 * 출력으로 받은 글쇠 묶음을 Clutter 가상 키보드로 친다. 파이프는 둘만 쓰므로 다른 프로그램이
 * 글쇠를 끼워 넣거나 엿볼 수 없다. D-Bus 로는 보이기·숨기기·바꾸기만 받는다.
 *
 * 글쇠 묶음은 로그에 남기지 않는다.
 */

import GLib from 'gi://GLib';
import Gio from 'gi://Gio';
import Clutter from 'gi://Clutter';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import { unimLog, unimError } from './logging.js';

const PROGRAM = 'unim-osk';
/** 화면 키보드와 숫자패드 팝업. 같은 프로그램이지만 프로세스가 따로라 하나씩 만든다. */
const KINDS = {
    keyboard: { path: '/org/atit/unim/ScreenKeyboard', args: [] },
    pad: { path: '/org/atit/unim/KeypadPopup', args: ['--pad'] },
};
const INTERFACE = `<node><interface name="org.atit.unim.ScreenKeyboard">
  <method name="Show"/><method name="Wait"/><method name="Hide"/><method name="Toggle"/>
</interface></node>`;
/** 한 줄: `29+ 46+ 46- 29-` (evdev 번호와 누름/뗌). 앞의 `num` 은 NumLock 이 꺼져 있으면 먼저 켜라는 뜻이다. */
const BURST = /^(?:num )?\d{1,3}[+-](?: \d{1,3}[+-])*$/;
const MAX_KEY = 255;
const NUM_LOCK = 69;

/** 잠금 화면에서는 확장이 꺼진다. 풀린 뒤 다시 켤 때 보이던 것은 보이게, 숨어 기다리던 것은 숨은 채로 되살린다. */
const afterUnlock = {};

/**
 * 글쇠 묶음 한 줄을 푼다. 모양이 다르면 null.
 * @param {string} line
 * @returns {{code: number, down: boolean, num?: boolean}[]|null}
 */
export function parseBurst(line) {
    if (!BURST.test(line)) return null;
    const num = line.startsWith('num ');
    const keys = line.slice(num ? 4 : 0).split(' ').map(t => ({ code: parseInt(t, 10), down: t.endsWith('+') }));
    if (!keys.every(k => k.code > 0 && k.code <= MAX_KEY)) return null;
    keys[0].num = num;
    return keys;
}

export class ScreenKeyboard {
    /** @param {'keyboard'|'pad'} kind */
    constructor(kind = 'keyboard') {
        this._kind = kind;
        this._device = null;
        this._proc = null;
        this._stdin = null;
        this._cancellable = null;
        this._queue = [];
        this._pressed = new Set();
        this._waitId = 0;
        this._state = 'hidden';
        this._words = [];
        this._writing = false;
        this._a11y = new Gio.Settings({ schema_id: 'org.gnome.desktop.a11y.keyboard' });
        this._dbus = Gio.DBusExportedObject.wrapJSObject(INTERFACE, this);
        this._dbus.export(Gio.DBus.session, KINDS[kind].path);
        const last = afterUnlock[kind];
        delete afterUnlock[kind];
        if (last === 'shown') this.Show();
        // 숫자패드 팝업은 확장이 켜질 때마다 띄워 둔다. 설정에서 껐으면 스스로 바로 끝난다.
        else if (last === 'hidden' || (kind === 'pad' && GLib.find_program_in_path(PROGRAM))) this.Wait();
    }

    destroy() {
        if (this._proc && Main.sessionMode.isLocked) afterUnlock[this._kind] = this._state;
        this._dbus.unexport();
        this._stop();
        this._a11y = null;
    }

    // ── D-Bus ───────────────────────────────────────────────────────────

    Show() {
        if (this._proc) this._command('show');
        else this._start();
    }

    /** 숨은 채로 띄운다(로그인할 때). 입력 칸에 들어가면 앱이 스스로 나타난다. */
    Wait() {
        if (!this._proc) this._start('--background');
    }

    Hide() {
        if (this._proc) this._command('hide');
    }

    Toggle() {
        if (this._proc) this._command('toggle');
        else this._start();
    }

    // ── 프로세스 ────────────────────────────────────────────────────────

    _start(...args) {
        try {
            const seat = Clutter.get_default_backend().get_default_seat();
            this._device = seat.create_virtual_device(Clutter.InputDeviceType.KEYBOARD_DEVICE);
            this._proc = Gio.Subprocess.new([PROGRAM, '--gnome-pipe', ...KINDS[this._kind].args, ...args],
                Gio.SubprocessFlags.STDIN_PIPE | Gio.SubprocessFlags.STDOUT_PIPE);
        } catch (e) {
            unimError('OSK', `화면 키보드 실행 실패: ${e.message}`);
            this._stop();
            return;
        }
        this._cancellable = new Gio.Cancellable();
        this._stdin = this._proc.get_stdin_pipe();
        const out = new Gio.DataInputStream({ base_stream: this._proc.get_stdout_pipe() });
        this._read(out, this._cancellable);
        unimLog('OSK', '화면 키보드 시작');
    }

    _read(stream, cancellable) {
        stream.read_line_async(GLib.PRIORITY_DEFAULT, cancellable, (_s, res) => {
            let line = null;
            try {
                [line] = stream.read_line_finish_utf8(res);
            } catch (e) {
                if (e.matches?.(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED)) return;
                unimError('OSK', `읽기 실패: ${e.message}`);
            }
            if (cancellable.is_cancelled()) return;
            if (line === null) {
                // 끝났거나 죽었다.
                this._stop();
                return;
            }
            const keys = parseBurst(line);
            if (line === 'shown' || line === 'hidden') {
                this._state = line;
            } else if (keys) {
                this._queue.push(...keys);
                this._play();
            } else {
                unimError('OSK', '모르는 줄을 버림');
            }
            this._read(stream, cancellable);
        });
    }

    /**
     * 실제로 누른 글쇠를 창에 알린다. 창이 보이는 동안만, 비밀번호 칸이 아닐 때만 부른다(부르는 쪽이 거른다).
     * 우리가 친 글쇠는 뺀다. 창이 밀려 있으면 누름을 버린다.
     * @param {number} code - evdev 번호
     * @param {boolean} down
     */
    realKey(code, down) {
        if (!this._proc || this._state !== 'shown' || this._pressed.has(code)) return;
        if (down && this._words.length > 32) return;
        this._command(`key ${code}${down ? '+' : '-'}`);
    }

    _command(word) {
        this._words.push(word);
        this._write();
    }

    /** 앱이 멈춰 파이프가 차도 셸이 기다리지 않게 비동기로 하나씩 쓴다. */
    _write() {
        if (this._writing || this._words.length === 0) return;
        this._writing = true;
        const [stream, cancellable] = [this._stdin, this._cancellable];
        const bytes = new TextEncoder().encode(`${this._words.shift()}\n`);
        stream.write_all_async(bytes, GLib.PRIORITY_DEFAULT, cancellable, (_s, res) => {
            try {
                stream.write_all_finish(res);
            } catch (e) {
                if (cancellable.is_cancelled()) return;
                unimError('OSK', `명령 전달 실패: ${e.message}`);
                this._stop();
                return;
            }
            if (cancellable.is_cancelled()) return;
            this._writing = false;
            this._write();
        });
    }

    /** 표준 입력을 닫으면 앱이 스스로 끝난다. 눌린 채인 글쇠는 여기서 뗀다. */
    _stop() {
        this._cancellable?.cancel();
        this._cancellable = null;
        if (this._waitId) GLib.source_remove(this._waitId);
        this._waitId = 0;
        this._queue = [];
        this._words = [];
        this._writing = false;
        for (const code of [...this._pressed].reverse()) this._notify(code, false);
        this._pressed.clear();
        try {
            this._stdin?.close(null);
        } catch {
            // 이미 끝난 앱의 파이프.
        }
        this._stdin = null;
        this._proc = null;
        this._device = null;
    }

    // ── 글쇠 ────────────────────────────────────────────────────────────

    _notify(code, down) {
        this._device?.notify_key(GLib.get_monotonic_time(), code,
            down ? Clutter.KeyState.PRESSED : Clutter.KeyState.RELEASED);
    }

    _numLock() {
        return Clutter.get_default_backend().get_default_seat().get_keymap().get_num_lock_state();
    }

    /** 「느린 글쇠」가 켜져 있으면 그 시간만큼 누르고 있어야 눌린 것으로 쳐 준다. */
    _holdMs() {
        return this._a11y.get_boolean('slowkeys-enable') ? this._a11y.get_int('slowkeys-delay') + 30 : 0;
    }

    _play() {
        while (!this._waitId && this._queue.length > 0) {
            if (this._queue[0].num && !this._numLock()) {
                this._queue[0].num = false;
                this._queue.unshift({ code: NUM_LOCK, down: true }, { code: NUM_LOCK, down: false });
            }
            const { code, down } = this._queue.shift();
            this._notify(code, down);
            if (!down) {
                this._pressed.delete(code);
                continue;
            }
            this._pressed.add(code);
            const hold = this._holdMs();
            if (hold > 0) {
                this._waitId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, hold, () => {
                    this._waitId = 0;
                    this._play();
                    return GLib.SOURCE_REMOVE;
                });
            }
        }
    }
}
