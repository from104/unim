/**
 * 패널 메뉴의 「한글 자판」·「영문 자판」·「숫자패드」·「음성 모델」 빠른 선택 하위 메뉴.
 *
 * 항목·차례·이름은 데몬의 GetQuickMenu(JSON, 코어 crates/core/unim/src/quick_menu.rs)가 정하고 여기서는 그리기만
 * 한다. 고른 값은 SetConfig 로 쓴다. 전부 비동기다.
 *
 * @module quick_select
 */

import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Pango from 'gi://Pango';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import { gettext as _ } from 'resource:///org/gnome/shell/extensions/extension.js';
import { unimLog, unimError } from './logging.js';

/** GetQuickMenu 의 칸 이름. 데몬 SetConfig 의 키와 같다. 메뉴에 보이는 차례다. */
const SECTIONS = ['korean_layout', 'english_layout', 'korean_keypad_layout', 'voice_model'];

export class QuickSelect {
    /** @param {PopupMenu.PopupMenu} menu - 하위 메뉴를 붙일 메뉴(지금 끝에 붙인다) */
    constructor(menu) {
        this._cancellable = new Gio.Cancellable();
        this._seq = 0;    // 요청 세대. 늦게 온 옛 응답을 버린다
        this._shown = ''; // 지금 그려 둔 JSON
        this._items = {};
        for (const key of SECTIONS) {
            const item = new PopupMenu.PopupSubMenuMenuItem('');
            item.label.clutter_text.ellipsize = Pango.EllipsizeMode.END;
            item.visible = false;
            menu.addMenuItem(item);
            this._items[key] = item;
        }
        this._separator = new PopupMenu.PopupSeparatorMenuItem();
        this._separator.visible = false;
        menu.addMenuItem(this._separator);
    }

    /**
     * 데몬에서 목록을 새로 읽는다. 데몬이 없거나 이 기능이 없는 옛 판이면 숨긴다.
     * @param {?Gio.DBusProxy} proxy - 연결된 InputMethod 프록시. 없으면 null
     */
    refresh(proxy) {
        const seq = ++this._seq;
        this._proxy = proxy;
        if (!proxy) {
            this._show('');
            return;
        }
        const korean = GLib.get_language_names()[0].startsWith('ko');
        proxy.call('GetQuickMenu', new GLib.Variant('(b)', [korean]),
            Gio.DBusCallFlags.NONE, 3000, this._cancellable, (source, res) => {
                let json = '';
                try {
                    [json] = source.call_finish(res).deep_unpack();
                } catch (e) {
                    if (e.matches?.(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED)) return;
                    unimLog('INDICATOR', ` GetQuickMenu 실패: ${e.message}`);
                }
                if (seq !== this._seq) return;
                this._show(json);
            });
    }

    _show(json) {
        if (json === this._shown) return;
        let data = {};
        try {
            data = json ? JSON.parse(json) : {};
        } catch (e) {
            unimError('INDICATOR', ` GetQuickMenu 해석 실패: ${e.message}`);
        }
        this._shown = json;
        for (const key of SECTIONS)
            this._fill(key, data[key] ?? { items: [] });
        this._separator.visible = SECTIONS.some(key => this._items[key].visible);
    }

    _fill(key, { title, current, items }) {
        const root = this._items[key];
        // 모델 파일만 있고 음성 꾸러미가 없으면 골라도 쓸 데가 없다.
        root.visible = items.length > 0
            && (key !== 'voice_model' || GLib.find_program_in_path('unim-voice') !== null);
        root.menu.removeAll();
        const chosen = items.find(i => i.id === current);
        root.label.text = chosen ? `${title}: ${chosen.label}` : title ?? '';

        let group = '';
        let rows = null;
        for (const { id, label, group: name } of items) {
            if (name !== group) {
                group = name;
                const members = items.filter(i => i.group === name);
                rows = this._addGroup(root.menu, name, members.length, members.some(i => i.id === current));
            }
            const row = new PopupMenu.PopupMenuItem(label);
            row.setOrnament(id === current ? PopupMenu.Ornament.DOT : PopupMenu.Ornament.NONE);
            if (id === current)
                row.add_style_class_name('unim-menu-selected');
            row.connect('activate', () => this._choose(key, id, current));
            row.connect('key-focus-in', () => this._scrollTo(root.menu, row));
            root.menu.addMenuItem(row);
            if (rows) {
                rows.list.push(row);
                row.visible = rows.open;
            }
        }
    }

    /** 접고 펴는 묶음 제목. 하위 메뉴 안에 하위 메뉴를 또 둘 수 없어(바깥 것이 닫힌다) 직접 접는다. */
    _addGroup(menu, name, count, open) {
        const rows = { open, list: [] };
        const head = new PopupMenu.PopupMenuItem('');
        head.add_style_class_name('unim-menu-group');
        const draw = () => {
            head.label.text = `${rows.open ? '▾' : '▸'} ${name} (${count})`;
        };
        // 메뉴를 닫지 않고 묶음만 접거나 편다.
        head.activate = () => {
            rows.open = !rows.open;
            for (const row of rows.list)
                row.visible = rows.open;
            draw();
            // 셸은 하위 메뉴를 열 때만 스크롤이 필요한지 잰다. 길이가 바뀌었으니 다시 열어 재게 한다.
            menu.close(false);
            menu.open(false);
            head.grab_key_focus();
            this._scrollTo(menu, head);
        };
        draw();
        head.connect('key-focus-in', () => this._scrollTo(menu, head));
        menu.addMenuItem(head);
        return rows;
    }

    /** 긴 하위 메뉴에서 키보드로 옮겨 간 줄이 보이게 한다(셸은 해 주지 않는다). */
    _scrollTo(menu, row) {
        const view = menu.actor;
        const adj = view.vadjustment ?? view.vscroll?.adjustment;
        if (!adj) return;
        const { y1, y2 } = row.get_allocation_box();
        if (y1 < adj.value)
            adj.value = y1;
        else if (y2 > adj.value + adj.page_size)
            adj.value = y2 - adj.page_size;
    }

    _choose(key, id, current) {
        const proxy = this._proxy;
        if (!proxy || id === current) return;
        proxy.call('SetConfig', new GLib.Variant('(ss)', [key, id]),
            Gio.DBusCallFlags.NONE, 3000, this._cancellable, (source, res) => {
                try {
                    source.call_finish(res);
                } catch (e) {
                    if (e.matches?.(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED)) return;
                    unimError('INDICATOR', ` SetConfig(${key}) 실패: ${e.message}`);
                    Main.notify('UNIM', _('설정을 바꾸지 못했습니다.'));
                }
                // 그사이 데몬이 다시 떴으면 새 연결로 읽은 목록을 옛 연결의 것으로 덮지 않는다.
                if (source === this._proxy) this.refresh(source);
            });
    }

    destroy() {
        this._seq++;
        this._cancellable.cancel();
        this._proxy = null;
    }
}
