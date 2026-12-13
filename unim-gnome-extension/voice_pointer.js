/**
 * 음성 막대용 포인터 제스처 — 눌러서 끌기·클릭 구분.
 *
 * 막대는 앱의 키보드 포커스를 뺏으면 안 된다(데몬 포커스 게이트가 음성 글 커밋을 거부). 그래서
 * Main.pushModal·PopupMenu·St.Entry·stage.set_key_focus 뿐 아니라 **global.stage.grab 도 쓰지
 * 않는다** — grab 을 걸면 Mutter 가 Wayland 키보드 포커스를 앱에서 떼어 데몬에 Reset+FocusOut 이
 * 가고, 조합 중이던 글자가 앱에 안 들어간다(실측). 대신 누르는 순간부터 버튼을 뗄 때까지 약 16ms
 * 주기로 global.get_pointer() 의 좌표·버튼 마스크를 읽어 이동·뗌을 판단한다. 포커스는 건드리지 않는다.
 *
 * @module voice_pointer
 */

import Clutter from 'gi://Clutter';
import GLib from 'gi://GLib';

/** 이만큼(px) 이상 움직여야 끌기, 미만은 클릭 — 기현님 발 마우스 떨림 허용 */
export const DRAG_THRESHOLD = 8;

/** 지금 누르고 있는 제스처의 정리 함수 — 새 누름이 오면 놓친 뗌으로 남은 이전 제스처를 먼저 정리한다. */
let activeEnd = null;

/** 폴링 주기(ms) */
const POLL_MS = 16;

/**
 * @param {Clutter.Actor} actor - reactive 여야 한다
 * @param {object} h
 * @param {number} [h.threshold] - 끌기 임계값(px, 기본 8)
 * @param {function(number, number)} [h.onPress]
 * @param {function(number, number)} [h.onDragStart] - 눌렀던 좌표
 * @param {function(number, number, number, number)} [h.onDrag] - 현재 x,y · 누른 x,y
 * @param {function(number, number)} [h.onDragEnd]
 * @param {function(number, number)} [h.onClick] - 임계값 미만으로 뗐을 때
 */
export function attachPointer(actor, h) {
    const threshold = h.threshold ?? DRAG_THRESHOLD;
    let dragging = false;
    let sx = 0;
    let sy = 0;
    let timer = 0;

    const stop = () => {
        if (timer) {
            GLib.source_remove(timer);
            timer = 0;
        }
        if (activeEnd === stop) activeEnd = null;
    };

    const tick = () => {
        const [x, y, mods] = global.get_pointer();
        if (!(mods & Clutter.ModifierType.BUTTON1_MASK)) {
            const was = dragging;
            dragging = false;
            timer = 0;                       // SOURCE_REMOVE 로 끝나므로 source_remove 하지 않는다
            if (activeEnd === stop) activeEnd = null;
            if (was) h.onDragEnd?.(x, y);
            else h.onClick?.(x, y);
            return GLib.SOURCE_REMOVE;
        }
        if (!dragging && Math.hypot(x - sx, y - sy) >= threshold) {
            dragging = true;
            h.onDragStart?.(sx, sy);
        }
        if (dragging)
            h.onDrag?.(x, y, sx, sy);
        return GLib.SOURCE_CONTINUE;
    };

    actor.connect('button-press-event', (_a, ev) => {
        if (ev.get_button() !== Clutter.BUTTON_PRIMARY)
            return Clutter.EVENT_PROPAGATE;
        // 뗌을 놓쳐 남은 제스처가 있으면(같은 막대든 다른 버튼이든) 버리고 새로 시작한다.
        if (activeEnd) activeEnd();
        [sx, sy] = ev.get_coords();
        dragging = false;
        activeEnd = stop;
        timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, POLL_MS, tick);
        h.onPress?.(sx, sy);
        return Clutter.EVENT_STOP;
    });
    actor.connect('destroy', stop);
}

/** 확장 disable 때 진행 중인 제스처 타이머를 정리한다. */
export function cancelPointerGesture() {
    if (activeEnd) activeEnd();
}
