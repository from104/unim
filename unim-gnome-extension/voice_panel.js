/**
 * 음성 막대의 톱니 창 — 마이크 고르기 · 마이크 볼륨 · 신호음 · 연산 장치.
 *
 * PopupMenu 는 키 grab 을 걸어 앱 포커스를 가져갈 수 있으므로 **쓰지 않는다**. St.BoxLayout 을
 * Chrome 에 올린 자체 패널이고, 바깥 클릭은 stage captured-event 로 감지하되 이벤트는 그대로
 * 흘려보낸다(PROPAGATE, grab 없음). 행 높이는 모두 48px 이상(기현님 발 마우스).
 *
 * 마이크 목록·볼륨은 Gvc(MixerControl). 연산 장치는 `unim-voice --list-devices` 를 비동기 3초
 * 제한으로 조사해 **GPU 없음이 확인됐을 때만** gpu 항목을 막는다(IME_BEHAVIOR §3.13).
 *
 * @module voice_panel
 */

import St from 'gi://St';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Clutter from 'gi://Clutter';
import Gvc from 'gi://Gvc';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import { gettext as _ } from 'resource:///org/gnome/shell/extensions/extension.js';
import { unimLog } from './logging.js';
import { attachPointer } from './voice_pointer.js';

const PROBE_TIMEOUT_MS = 3000;
const ROW_H = 48;
/** 패널과 작은 막대 사이 간격(px) */
const GAP = 10;

export class VoicePanel {
    /**
     * @param {import('./voice_settings.js').VoiceSettings} settings
     */
    constructor(settings) {
        this._settings = settings;
        this._panel = null;
        this._open = false;
        this._capId = 0;
        this._pollId = 0;
        this._focusId = 0;
        this._wasDown = false;
        this._anchor = null;      // 작은 막대 actor — 위치 기준
        this._gear = null;        // 톱니 버튼 — 바깥 클릭 판정에서 제외
        this._mixer = null;
        this._mixerIds = [];
        this._gpu = 'unknown';    // unknown · found · none
        this._probing = false;
        this._micRows = [];
        this._micBox = null;
        this._rows = {};
        this._sliderFill = null;
        this._sliderTrack = null;
        this._volLabel = null;
        this._volStream = null;
        this._refreshId = 0;
        this._probeTimer = 0;
        this._probeCancel = null;
        this._probeProc = null;
    }

    get isOpen() { return this._open; }

    /** @param {St.Widget} anchor 작은 막대  @param {St.Widget} gear 톱니 버튼 */
    setAnchor(anchor, gear) {
        this._anchor = anchor;
        this._gear = gear;
    }

    toggle() {
        if (this._open) this.close();
        else this.open();
    }

    open() {
        if (this._open || !this._anchor) return;
        this._settings.refresh();
        this._ensureMixer();
        this._probeGpu();
        this._build();
        this._open = true;
        this._capId = global.stage.connect('captured-event', (_s, ev) => this._onStageEvent(ev));
        // 앱 창(Wayland 클라이언트)을 누르는 클릭은 stage captured-event 로 안 보인다(실측). 그래서
        // 포인터 버튼 상태를 짧게 훑어 "눌리는 순간"을 잡는다 — grab·포커스 이동 없이.
        this._wasDown = !!(global.get_pointer()[2] & Clutter.ModifierType.BUTTON1_MASK);
        this._pollId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 30, () => {
            const [x, y, mods] = global.get_pointer();
            const down = !!(mods & Clutter.ModifierType.BUTTON1_MASK);
            if (down && !this._wasDown) this._onPress(x, y);
            this._wasDown = down;
            return this._open ? GLib.SOURCE_CONTINUE : GLib.SOURCE_REMOVE;
        });
        // 다른 창으로 포커스가 옮겨 가면(Alt+Tab 등) 닫는다.
        this._focusId = global.display.connect('notify::focus-window', () => this.close());
        this._refresh();
        this.place();
    }

    close() {
        if (!this._open) return;
        this._open = false;
        if (this._capId) {
            global.stage.disconnect(this._capId);
            this._capId = 0;
        }
        if (this._pollId) {
            GLib.source_remove(this._pollId);
            this._pollId = 0;
        }
        if (this._focusId) {
            global.display.disconnect(this._focusId);
            this._focusId = 0;
        }
        if (this._panel) {
            Main.layoutManager.removeChrome(this._panel);
            this._panel.destroy();
            this._panel = null;
        }
        this._micRows = [];
        this._rows = {};
    }

    /** 설정이 바뀌었을 때(읽기·신호) 보이는 표시를 맞춘다. */
    onSettingsChanged() {
        if (this._open) this._refresh();
    }

    destroy() {
        this.close();
        if (this._probeTimer) {
            GLib.source_remove(this._probeTimer);
            this._probeTimer = 0;
        }
        if (this._probeCancel) {
            this._probeCancel.cancel();
            this._probeProc?.force_exit();
            this._probeCancel = this._probeProc = null;
            this._probing = false;
        }
        if (this._refreshId) {
            GLib.source_remove(this._refreshId);
            this._refreshId = 0;
        }
        if (this._mixer) {
            for (const id of this._mixerIds) this._mixer.disconnect(id);
            this._mixerIds = [];
            this._mixer.close();
            this._mixer = null;
        }
    }

    /** 바깥 누름이면 닫는다. 이벤트는 항상 흘려보낸다. */
    _onStageEvent(ev) {
        if (ev.type() === Clutter.EventType.BUTTON_PRESS) {
            const [x, y] = ev.get_coords();
            this._onPress(x, y);
        }
        return Clutter.EVENT_PROPAGATE;
    }

    /** 점 (x,y) 를 눌렀을 때: 패널·톱니 버튼 밖이면 닫는다. */
    _onPress(x, y) {
        if (!this._panel) return;
        const inside = a => {
            if (!a) return false;
            const [ax, ay] = a.get_transformed_position();
            const [aw, ah] = a.get_transformed_size();
            return x >= ax && x <= ax + aw && y >= ay && y <= ay + ah;
        };
        // 톱니 버튼은 자기 클릭이 토글하므로 여기서 닫지 않는다.
        if (!inside(this._panel) && !inside(this._gear))
            this.close();
    }

    // ── Gvc ────────────────────────────────────────────────────────────

    _ensureMixer() {
        if (this._mixer) return;
        try {
            this._mixer = new Gvc.MixerControl({ name: 'UNIM Voice Bar' });
            const again = () => this._scheduleRefresh();
            for (const sig of ['state-changed', 'stream-added', 'stream-removed', 'default-source-changed'])
                this._mixerIds.push(this._mixer.connect(sig, again));
            this._mixer.open();
        } catch (e) {
            unimLog('VOICE', `Gvc 열기 실패: ${e.message}`);
            this._mixer = null;
        }
    }

    /** 입력 장치(모니터 제외). */
    _sources() {
        if (!this._mixer || this._mixer.get_state() !== Gvc.MixerControlState.READY) return [];
        return this._mixer.get_sources().filter(s => !s.name?.endsWith('.monitor'));
    }

    /** 볼륨을 바꿀 대상: 고른 마이크, 없으면 기본 입력. */
    _targetStream() {
        if (!this._mixer || this._mixer.get_state() !== Gvc.MixerControlState.READY) return null;
        const mic = this._settings.microphone;
        if (mic) {
            const s = this._sources().find(s => s.name === mic);
            if (s) return s;
        }
        return this._mixer.get_default_source();
    }

    /** 시험에서 가짜로 갈아끼우는 지점 — 실제 마이크 볼륨을 바꾸는 유일한 곳. */
    _pushVolume(stream, vol) {
        stream.volume = vol;
        stream.push_volume();
    }

    _scheduleRefresh() {
        if (!this._open || this._refreshId) return;
        this._refreshId = GLib.idle_add(GLib.PRIORITY_DEFAULT_IDLE, () => {
            this._refreshId = 0;
            if (this._open) {
                this._buildMics();
                this._refresh();
                this.place();
            }
            return GLib.SOURCE_REMOVE;
        });
    }

    // ── GPU 조사 ────────────────────────────────────────────────────────

    _probeGpu() {
        if (this._gpu !== 'unknown' || this._probing) return;
        this._probing = true;
        let proc;
        try {
            proc = Gio.Subprocess.new(['unim-voice', '--list-devices'],
                Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_SILENCE);
        } catch (e) {
            this._probing = false;          // 바이너리 없음 → 확인 못 함(막지 않음)
            return;
        }
        const cancel = new Gio.Cancellable();
        this._probeCancel = cancel;
        this._probeProc = proc;
        this._probeTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, PROBE_TIMEOUT_MS, () => {
            this._probeTimer = 0;               // SOURCE_REMOVE 로 끝나므로 source_remove 하지 않는다
            cancel.cancel();
            proc.force_exit();
            return GLib.SOURCE_REMOVE;
        });
        proc.communicate_utf8_async(null, cancel, (p, res) => {
            if (this._probeTimer) {
                GLib.source_remove(this._probeTimer);
                this._probeTimer = 0;
            }
            this._probeCancel = this._probeProc = null;
            this._probing = false;
            try {
                const [, out] = p.communicate_utf8_finish(res);
                if (!p.get_successful()) return;       // 실패는 막지 않는다
                const found = out.split('\n').some(l => l.startsWith('gpu\t'));
                this._gpu = found ? 'found' : 'none';
                unimLog('VOICE', `연산 장치 조사: ${this._gpu}`);
                if (this._open) this._refresh();
            } catch (_e) { /* 시간 초과·취소 — 확인 못 함 */ }
        });
    }

    // ── 위젯 ───────────────────────────────────────────────────────────

    /** 클릭 가능한 큰 행. */
    _row(text, onClick) {
        const row = new St.BoxLayout({
            style_class: 'unim-voice-row', reactive: true, can_focus: false, track_hover: true,
            x_expand: true,
        });
        row.set_height(ROW_H);
        const label = new St.Label({ text, y_align: Clutter.ActorAlign.CENTER, x_expand: true });
        label.clutter_text.ellipsize = 3;   // Pango.EllipsizeMode.END — 긴 장치 이름은 줄임표
        row.add_child(label);
        row._label = label;
        attachPointer(row, { onClick: () => onClick(row) });
        return row;
    }

    _header(text) {
        return new St.Label({ text, style_class: 'unim-voice-panel-head' });
    }

    _build() {
        const p = new St.BoxLayout({
            style_class: 'unim-voice-panel', vertical: true, reactive: true, can_focus: false,
        });
        // 패널 안의 아무 곳이나 눌러도 아래 창으로 새지 않게 막는다(빈 곳).
        p.connect('button-press-event', () => Clutter.EVENT_STOP);
        p.connect('button-release-event', () => Clutter.EVENT_STOP);

        p.add_child(this._header(_('마이크')));
        this._micBox = new St.BoxLayout({ vertical: true });
        p.add_child(this._micBox);

        p.add_child(this._header(_('마이크 볼륨')));
        p.add_child(this._buildSlider());

        p.add_child(this._header(_('신호음')));
        this._rows.beep = this._row('', () => this._settings.set('voice_beep', this._settings.beep ? 'false' : 'true'));
        p.add_child(this._rows.beep);

        p.add_child(this._header(_('연산 장치')));
        for (const [val, name] of [['auto', _('자동')], ['gpu', _('GPU')], ['cpu', _('CPU')]]) {
            const r = this._row(name, () => {
                if (val === 'gpu' && this._gpu === 'none') return;
                this._settings.set('voice_backend', val);
            });
            r._val = val;
            r._name = name;
            this._rows[`backend_${val}`] = r;
            p.add_child(r);
        }

        this._panel = p;
        Main.layoutManager.addChrome(p, { affectsStruts: false, trackFullscreen: false });
        this._buildMics();
    }

    _buildMics() {
        if (!this._micBox) return;
        this._micBox.destroy_all_children();
        this._micRows = [];
        const add = (name, desc) => {
            const r = this._row(desc, () => this._settings.set('voice_microphone', name));
            r._mic = name;
            r._desc = desc;
            this._micRows.push(r);
            this._micBox.add_child(r);
        };
        add('', _('시스템 기본'));
        for (const s of this._sources())
            add(s.name, s.description || s.name);
    }

    _buildSlider() {
        const row = new St.BoxLayout({ style_class: 'unim-voice-row', x_expand: true });
        row.set_height(ROW_H);
        // 눌리는 영역은 48px(오른발 마우스), 보이는 막대는 28px — BinLayout 으로 가운데에 겹친다.
        const track = new St.Widget({
            reactive: true, can_focus: false, layout_manager: new Clutter.BinLayout(),
            x_expand: true, y_align: Clutter.ActorAlign.CENTER, height: 48,
        });
        const bg = new St.Widget({
            style_class: 'unim-voice-slider', x_expand: true, y_expand: true,
            x_align: Clutter.ActorAlign.FILL, y_align: Clutter.ActorAlign.CENTER, height: 28,
        });
        const fill = new St.Widget({
            style_class: 'unim-voice-slider-fill', height: 28,
            x_align: Clutter.ActorAlign.START, y_align: Clutter.ActorAlign.CENTER,
        });
        track.add_child(bg);
        track.add_child(fill);
        const label = new St.Label({ style_class: 'unim-voice-vol', y_align: Clutter.ActorAlign.CENTER });
        row.add_child(track);
        row.add_child(label);
        this._sliderTrack = track;
        this._sliderFill = fill;
        this._volLabel = label;

        const setFromX = x => {
            const s = this._volStream;
            if (!s) return;
            const [tx] = track.get_transformed_position();
            const w = track.get_transformed_size()[0] || 1;
            const frac = Math.min(1, Math.max(0, (x - tx) / w));
            this._pushVolume(s, Math.round(frac * this._maxVol()));
            this._showVolume(frac);
        };
        attachPointer(track, {
            threshold: 0,
            onPress: x => setFromX(x),
            onDrag: x => setFromX(x),
        });
        return row;
    }

    _maxVol() {
        return this._mixer?.get_vol_max_norm() || 65536;
    }

    _showVolume(frac) {
        const w = this._sliderTrack.get_transformed_size()[0] || this._sliderTrack.width;
        this._sliderFill.set_width(Math.round(w * frac));
        this._volLabel.set_text(`${Math.round(frac * 100)}%`);
    }

    /** 설정·장치 상태를 행 표시에 반영한다(위젯은 그대로, 글만 바꾼다). */
    _refresh() {
        if (!this._panel) return;
        const mark = on => (on ? '●' : '○');
        for (const r of this._micRows)
            r._label.set_text(`${mark(r._mic === this._settings.microphone)}  ${r._desc}`);
        this._rows.beep._label.set_text(`${this._settings.beep ? '☑' : '☐'}  ${_('신호음 켜기')}`);
        for (const v of ['auto', 'gpu', 'cpu']) {
            const r = this._rows[`backend_${v}`];
            const blocked = v === 'gpu' && this._gpu === 'none';
            r._label.set_text(`${mark(this._settings.backend === v)}  ${r._name}${blocked ? `  (${_('GPU 없음')})` : ''}`);
            r.opacity = blocked ? 110 : 255;
        }
        this._volStream = this._targetStream();
        if (this._volStream) {
            this._sliderTrack.opacity = 255;
            const frac = Math.min(1, this._volStream.volume / this._maxVol());
            // 트랙 너비는 배치 뒤에 알 수 있어 한 박자 늦춘다.
            GLib.idle_add(GLib.PRIORITY_DEFAULT_IDLE, () => {
                if (this._open && this._sliderTrack) this._showVolume(frac);
                return GLib.SOURCE_REMOVE;
            });
        } else {
            this._sliderTrack.opacity = 110;
            this._volLabel.set_text('--');
            this._sliderFill.set_width(0);
        }
    }

    /** 작은 막대 위(공간 모자라면 아래)에 놓고 화면 밖으로 안 나가게 당긴다. */
    place() {
        if (!this._panel || !this._anchor) return;
        const [ax, ay] = this._anchor.get_transformed_position();
        const [aw, ah] = this._anchor.get_transformed_size();
        const [, pw] = this._panel.get_preferred_width(-1);
        const [, ph] = this._panel.get_preferred_height(pw);
        const cx = ax + aw / 2;
        const mon = Main.layoutManager.monitors.find(m =>
            cx >= m.x && cx < m.x + m.width && ay + ah / 2 >= m.y && ay + ah / 2 < m.y + m.height)
            ?? Main.layoutManager.primaryMonitor;
        if (!mon) return;
        // 작은 막대 위가 우선, 모자라면 아래, 둘 다 모자라면(패널이 화면보다 키가 클 때 등) 옆.
        // 어느 쪽이든 막대를 가리지 않게 한다 — 톱니를 다시 눌러 닫을 수 있어야 한다.
        let x = Math.min(Math.max(cx - pw / 2, mon.x), mon.x + mon.width - pw);
        let y;
        if (ay - GAP - ph >= mon.y) {
            y = ay - GAP - ph;
        } else if (ay + ah + GAP + ph <= mon.y + mon.height) {
            y = ay + ah + GAP;
        } else {
            y = Math.min(Math.max(ay + ah / 2 - ph / 2, mon.y), mon.y + mon.height - ph);
            x = ax - GAP - pw >= mon.x ? ax - GAP - pw : ax + aw + GAP;
            x = Math.min(Math.max(x, mon.x), mon.x + mon.width - pw);
        }
        this._panel.set_position(Math.round(x), Math.round(y));
    }
}
