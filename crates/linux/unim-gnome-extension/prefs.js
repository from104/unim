/**
 * UNIM GNOME Shell Extension — Preferences
 *
 * 단일 창구화(SSoT = config.json) 정책에 따라 GNOME Shell API에 직접
 * 의존하는 5개 설정만 노출한다. 자판·입력 모드·오타 교정 등 일반 설정은
 * `unim-settings`로 리다이렉트한다.
 */

import Gio from 'gi://Gio';
import Adw from 'gi://Adw';
import Gdk from 'gi://Gdk';
import Gtk from 'gi://Gtk';
import GLib from 'gi://GLib';
import {ExtensionPreferences, gettext as _} from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';
import { unimLog, unimError } from './logging.js';

// ============================================
// UNIM 디자인 토큰 — 값의 출처: docs/branding/design-tokens.md (§7 기준값)
// Slint 판(crates/apps/unim-gui-common/ui/theme.slint)과 같은 값을 쓴다. 값을 고치면 두 곳을 함께 맞춘다.
// GTK CSS 는 이 파일의 TOKENS 하나에서만 값을 읽는다(아래 buildPrefsCss).
// ============================================
const TOKENS = {
    // §1 색상 [다크, 라이트]
    bg:          ['#0F1115', '#F5F6F8'],                         // §1.1 창 바탕
    surface:     ['#16181D', '#FFFFFF'],                         // §1.1 카드·팝오버
    raised:      ['#1F2228', '#ECEEF2'],                         // §1.1 보조 버튼·눌린 행
    field:       ['#1B1E24', '#FFFFFF'],                         // §1.1 입력칸
    off:         ['#3A3F4A', '#C9CDD5'],                         // §1.1 꺼진 스위치
    line:        ['rgba(255,255,255,.07)', 'rgba(16,24,40,.08)'], // §1.2 카드 테두리·행 구분선
    lineStrong:  ['rgba(255,255,255,.16)', 'rgba(16,24,40,.18)'], // §1.2 입력칸·팝오버 테두리
    text:        ['#E8EAEF', '#161922'],                         // §1.3 본문
    textDim:     ['#8C93A3', '#5D6473'],                         // §1.3 설명
    onAccent:    ['#FFFFFF', '#FFFFFF'],                         // §1.3 강조 위 글자·스위치 손잡이
    accent:      ['#6EA6FF', '#2563EB'],                         // §1.4 강조 글자·포커스
    accentBg:    ['#3B82F6', '#2563EB'],                         // §1.4 켜진 스위치
    accentSoft:  ['rgba(110,166,255,.16)', 'rgba(37,99,235,.10)'], // §1.4 선택·포커스 링
    // §1 그림자 (§5): shadow-card 는 라이트만, shadow-popup 은 공통
    shadowCard:  ['none', '0 1px 2px rgba(16,24,40,.04), 0 8px 24px rgba(16,24,40,.05)'],
    shadowPopup: ['0 18px 48px rgba(0,0,0,.4)', '0 18px 48px rgba(0,0,0,.4)'],
    // §2 글꼴
    fontSans: '"Noto Sans KR", system-ui, sans-serif',
    fontMono: '"JetBrains Mono", monospace',
    // §3.2 고정 크기 (px)
    sizeRow: 56, sizeControl: 36, sizeButtonSm: 34, switchW: 44, switchH: 26, switchKnob: 20,
    // §4 모서리 (px)
    radiusSm: 8, radiusMd: 10, radiusCard: 16,
};

/** 변환 단축키 그룹 설명. inactive 이면 동작 조건이 들어간 문장을 쓴다(번역 단위는 통문장). */
function SHORTCUT_GROUP_DESCRIPTION(inactive = false) {
    return inactive
        ? _('선택한 글을 한영 오타로 보고 변환해 교체합니다. 지금은 실시간 입력기가 꺼져 있거나 X11 세션이라 변환되지 않습니다.')
        : _('선택한 글을 한영 오타로 보고 변환해 교체합니다.');
}

/** Wayland 세션 여부. XDG_SESSION_TYPE 이 비어 있는 환경(중첩 세션 등)은 WAYLAND_DISPLAY 로 보조 판정한다. */
function isWaylandSession() {
    const type = GLib.getenv('XDG_SESSION_TYPE') || '';
    return type ? type === 'wayland' : !!GLib.getenv('WAYLAND_DISPLAY');
}

/** 중복 안내에 쓰는 단축키 이름. */
const SHORTCUT_NAMES = {
    'shortcut-normal': () => _('자동 변환 (영어 ↔ 한글)'),
    'shortcut-normal-reverse': () => _('한글 → 영어 (고정)'),
    'shortcut-register-userdict': () => _('선택 영역 등록'),
};

// §3.3 설정 창 기본 크기
const PREFS_DEFAULT_SIZE = [760, 640];

/**
 * 다크/라이트에 맞는 GTK4 CSS 문자열 — TOKENS 만 읽는다.
 * 글자 크기는 토큰 px 를 pt 로 환산(×0.75)해 쓴다: px 는 GNOME 글자 크기 배율을
 * 따르지 않는다. 14→10.5pt, 13→9.75pt, 12→9pt.
 */
function buildPrefsCss(dark) {
    const i = dark ? 0 : 1;
    const c = name => TOKENS[name][i];
    const t = TOKENS;
    const w = 'window.unim-prefs';
    return `
${w} {
    background-color: ${c('bg')};
    color: ${c('text')};
    font-family: ${t.fontSans};
}
${w} headerbar {
    background-color: ${c('bg')};
    color: ${c('text')};
    box-shadow: inset 0 -1px ${c('line')};
}
${w} preferencespage > scrolledwindow > viewport { background-color: transparent; }

/* §6 카드: 바탕 surface, 테두리 line, 모서리 radius-card */
${w} list.boxed-list {
    background-color: ${c('surface')};
    color: ${c('text')};
    border: 1px solid ${c('line')};
    border-radius: ${t.radiusCard}px;
    box-shadow: ${c('shadowCard')};
}
/* §6 설정 행: 제목·설명 왼쪽, 조절 도구 오른쪽. 행 사이 line */
${w} list.boxed-list > row {
    background-color: transparent;
    min-height: ${t.sizeRow}px;
    box-shadow: none;
}
${w} list.boxed-list > row + row { border-top: 1px solid ${c('line')}; }
${w} list.boxed-list > row:first-child { border-top-left-radius: ${t.radiusCard}px; border-top-right-radius: ${t.radiusCard}px; }
${w} list.boxed-list > row:last-child { border-bottom-left-radius: ${t.radiusCard}px; border-bottom-right-radius: ${t.radiusCard}px; }
${w} list.boxed-list > row.activatable:hover,
${w} list.boxed-list > row.activatable:active { background-color: ${c('raised')}; }
${w} list.boxed-list > row .title { font-size: 10.5pt; font-weight: 500; color: ${c('text')}; }
${w} list.boxed-list > row .subtitle { font-size: 9pt; font-weight: 400; color: ${c('textDim')}; opacity: 1; }
${w} list.boxed-list > row:disabled .title,
${w} list.boxed-list > row:disabled .subtitle { opacity: .6; }

/* §2 카드 제목 text-section 13/700, 그룹 설명 text-caption 12 */
${w} preferencesgroup box.labels > label.heading { font-size: 9.75pt; font-weight: 700; color: ${c('text')}; }
${w} preferencesgroup box.labels > label.body { font-size: 9pt; font-weight: 400; color: ${c('textDim')}; }

/* §6 스위치: 켜짐 accent-bg, 꺼짐 off, 손잡이 흰색 */
${w} switch {
    min-width: ${t.switchW}px;
    min-height: ${t.switchH}px;
    border-radius: ${t.switchH / 2}px;
    background-color: ${c('off')};
    border: none;
    box-shadow: none;
    outline-color: ${c('accent')};
}
${w} switch:checked { background-color: ${c('accentBg')}; }
${w} switch slider {
    min-width: ${t.switchKnob}px;
    min-height: ${t.switchKnob}px;
    margin: ${(t.switchH - t.switchKnob) / 2}px;
    border-radius: ${t.switchKnob / 2}px;
    background-color: ${c('onAccent')};
    background-image: none;
    border: none;
    box-shadow: none;
}

/* §3.2 입력칸 size-control 36, §1.2 테두리 line-strong */
${w} entry {
    min-height: ${t.sizeControl}px;
    background-color: ${c('field')};
    color: ${c('text')};
    border: 1px solid ${c('lineStrong')};
    border-radius: ${t.radiusMd}px;
    box-shadow: none;
}
${w} entry:focus-within {
    outline: none;
    border-color: ${c('accent')};
    box-shadow: inset 0 0 0 .5px ${c('accent')}, 0 0 0 3px ${c('accentSoft')};
}

/* §3.2 행 안 버튼 size-button-sm 34, 보조 버튼 raised */
${w} list.boxed-list button {
    min-height: ${t.sizeButtonSm}px;
    min-width: ${t.sizeButtonSm}px;
    border-radius: ${t.radiusMd}px;
    color: ${c('text')};
    box-shadow: none;
}
${w} list.boxed-list button.flat { background-color: transparent; }
${w} list.boxed-list button:hover,
${w} list.boxed-list button:active { background-color: ${c('raised')}; }

/* §1.1 선택칸(드롭다운) 팝오버 */
${w} popover > contents {
    background-color: ${c('surface')};
    color: ${c('text')};
    border: 1px solid ${c('lineStrong')};
    border-radius: ${t.radiusCard}px;
    box-shadow: ${c('shadowPopup')};
}
${w} popover modelbutton:hover,
${w} popover row:hover,
${w} popover listview row:hover { background-color: ${c('raised')}; }
${w} popover listview row { border-radius: ${t.radiusSm}px; }
${w} popover listview row:selected { background-color: ${c('accentSoft')}; color: ${c('accent')}; font-weight: 600; }

/* §5 포커스 링: 1.5px accent 테두리 */
${w} row:focus-visible,
${w} button:focus-visible,
${w} switch:focus-visible { outline: 1.5px solid ${c('accent')}; outline-offset: -1.5px; }
/* 바깥 3px accent-soft 링은 카드 안쪽에서 잘려, 단독으로 떠 있는 버튼·스위치에만 둔다 */
${w} button:focus-visible,
${w} switch:focus-visible { box-shadow: 0 0 0 3px ${c('accentSoft')}; }
`;
}

export default class UnimPreferences extends ExtensionPreferences {
    fillPreferencesWindow(window) {
        const settings = this.getSettings();

        this._applyDesignTokens(window);

        const page = new Adw.PreferencesPage({
            title: _('UNIM'),
            icon_name: 'input-keyboard-symbolic'
        });
        window.add(page);

        // ============================================
        // 일반 설정 리다이렉트
        // ============================================
        const generalGroup = new Adw.PreferencesGroup({
            title: _('일반 설정'),
            description: _('자판·입력 모드·오타 교정 등 일반 설정은 UNIM 설정 앱(unim-settings)에서 관리합니다.')
        });
        page.add(generalGroup);

        const launchRow = new Adw.ActionRow({
            title: _('UNIM 설정 앱 열기'),
            subtitle: _('자판, 모드, 단축키, 자동 교정 등 모든 일반 설정'),
            activatable: true
        });
        launchRow.add_suffix(new Gtk.Image({ icon_name: 'go-next-symbolic' }));
        launchRow.connect('activated', () => {
            try {
                Gio.Subprocess.new(
                    ['unim-settings'],
                    Gio.SubprocessFlags.NONE
                );
                unimLog('PREFS', 'unim-settings 실행');
                window.close();
            } catch (e) {
                unimError('PREFS', `unim-settings 실행 실패: ${e.message}`);
                try {
                    const toast = new Adw.Toast({
                        title: _('UNIM 설정 앱 실행 실패. 터미널에서 `unim-settings`를 직접 실행하세요.'),
                        timeout: 5
                    });
                    if (typeof window.add_toast === 'function') {
                        window.add_toast(toast);
                    }
                } catch (_toastErr) {
                    // Toast API 미지원 환경은 로그만
                }
            }
        });
        generalGroup.add(launchRow);

        // ============================================
        // 표시 (Shell API 의존)
        // ============================================
        const displayGroup = new Adw.PreferencesGroup({
            title: _('표시')
        });
        page.add(displayGroup);

        // 패널 클릭 동작 (왼쪽 클릭 한/영 전환 vs 메뉴)
        const clickOptions = new Gtk.StringList();
        clickOptions.append(_('왼쪽 클릭 = 한/영 전환'));
        clickOptions.append(_('왼쪽 클릭 = 메뉴 (GNOME 기본)'));
        const clickRow = new Adw.ComboRow({
            title: _('패널 클릭 동작'),
            subtitle: _('오른쪽 클릭은 항상 메뉴를 표시합니다.'),
            model: clickOptions,
        });
        const clickValues = ['toggle-mode', 'menu'];
        const currentClick = settings.get_string('panel-click-action');
        clickRow.set_selected(Math.max(0, clickValues.indexOf(currentClick)));
        clickRow.connect('notify::selected', () => {
            settings.set_string('panel-click-action', clickValues[clickRow.get_selected()]);
        });
        displayGroup.add(clickRow);

        this._addSwitch(displayGroup, settings, 'show-notification',
            _('변환 알림 표시'),
            _('변환·사전 등록 단축키의 결과를 알립니다. 자동 교정 알림은 UNIM 설정 앱에서 정합니다.'));

        // ============================================
        // 실시간 입력기 (Wayland 전용)
        // ============================================
        const imeGroup = new Adw.PreferencesGroup({
            title: _('실시간 입력기'),
            description: _('GNOME Wayland 세션 전용. 입력기 프레임워크(IBus) 없이 확장이 한글 입력을 직접 처리합니다.')
        });
        page.add(imeGroup);

        const imeRow = this._addSwitch(imeGroup, settings, 'enable-ime',
            _('실시간 입력기 (IME) 사용'),
            _('한글을 입력하는 대로 조합해 보여 줍니다. 아래 변환 단축키도 이 기능이 켜져 있어야 동작합니다.'));
        // Wayland가 아닐 때 비활성화
        const wayland = isWaylandSession();
        if (!wayland) {
            imeRow.set_sensitive(false);
            imeRow.set_subtitle(_('Wayland 세션에서만 사용 가능합니다.'));
        }

        // ============================================
        // 변환 단축키 (Main.wm.addKeybinding)
        // ============================================
        const shortcutGroup = new Adw.PreferencesGroup({
            title: _('변환 단축키'),
            description: SHORTCUT_GROUP_DESCRIPTION()
        });
        page.add(shortcutGroup);
        // 실시간 입력기가 꺼져 있으면(또는 X11) 변환이 앱에 들어가지 않는다 — 그룹 설명에 조건을 보인다.
        const syncShortcutHint = () => {
            const active = wayland && settings.get_boolean('enable-ime');
            shortcutGroup.set_description(SHORTCUT_GROUP_DESCRIPTION(!active));
        };
        // 창이 닫힌 뒤에는 이 핸들러가 남지 않게 한다(settings 객체는 창보다 오래 산다).
        const imeChangedId = settings.connect('changed::enable-ime', syncShortcutHint);
        window.connect('destroy', () => settings.disconnect(imeChangedId));
        syncShortcutHint();

        this._addShortcutRow(shortcutGroup, settings, 'shortcut-normal',
            _('자동 변환 (영어 ↔ 한글)'), _('gksrmf → 한글, 한글 → gksrmf (방향은 자동 판별)'), window);
        this._addShortcutRow(shortcutGroup, settings, 'shortcut-normal-reverse',
            _('한글 → 영어 (고정)'), _('ㅗ디ㅣㅐ → hello (항상 한글을 영어로)'), window);

        // ============================================
        // 자동 교정 사전 등록 단축키
        // ============================================
        const userDictGroup = new Adw.PreferencesGroup({
            title: _('자동 교정 사전 등록'),
            description: _('선택한 한글을 영문으로 변환해 역방향 자동 교정 사전에 추가합니다.')
        });
        page.add(userDictGroup);

        this._addShortcutRow(userDictGroup, settings, 'shortcut-register-userdict',
            _('선택 영역 등록'), _('ㅎㅑㅅ → git (CLI 명령어 등)'), window);
    }

    // --------------------------------------------
    // 디자인 토큰 적용: 다크/라이트는 Adw.StyleManager 를 따른다.
    // 위젯 구조는 그대로 두고 색·모서리·크기·글자만 CSS 로 입힌다.
    // 시스템 고대비(HighContrast) 테마일 때는 입히지 않는다.
    // --------------------------------------------
    _applyDesignTokens(window) {
        const display = window.get_display() ?? Gdk.Display.get_default();
        if (!display) return;
        const styleManager = Adw.StyleManager.get_default();
        const provider = new Gtk.CssProvider();
        const priority = Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION;

        window.set_default_size(...PREFS_DEFAULT_SIZE);

        const refresh = () => {
            if (styleManager.high_contrast) {
                window.remove_css_class('unim-prefs');
                return;
            }
            window.add_css_class('unim-prefs');
            const css = buildPrefsCss(styleManager.dark);
            // GNOME 45+ (GTK 4.12+) 의 API
            provider.load_from_string(css);
        };

        Gtk.StyleContext.add_provider_for_display(display, provider, priority);
        const darkId = styleManager.connect('notify::dark', refresh);
        const hcId = styleManager.connect('notify::high-contrast', refresh);
        refresh();

        // 창이 파괴될 때(닫기 취소 경로 포함 어떤 경로든) 한 번만 정리한다.
        let cleaned = false;
        const cleanup = () => {
            if (cleaned) return;
            cleaned = true;
            styleManager.disconnect(darkId);
            styleManager.disconnect(hcId);
            Gtk.StyleContext.remove_provider_for_display(display, provider);
        };
        window.connect('destroy', cleanup);
    }

    // --------------------------------------------
    // Helper: SwitchRow (returns row for post-tweak)
    // --------------------------------------------
    _addSwitch(group, settings, key, title, subtitle) {
        const row = new Adw.ActionRow({ title, subtitle: subtitle || '' });
        group.add(row);

        const toggle = new Gtk.Switch({
            active: settings.get_boolean(key),
            valign: Gtk.Align.CENTER
        });
        settings.bind(key, toggle, 'active', Gio.SettingsBindFlags.DEFAULT);

        row.add_suffix(toggle);
        row.activatable_widget = toggle;
        return row;
    }

    // --------------------------------------------
    // Helper: Shortcut row — 행을 누르면 다음 키 조합을 받는 대화상자를 연다.
    // GSettings 에는 accelerator 문자열(예 `<Super>k`)로 저장하고, 빈 값은 "사용 안 함"이다.
    // --------------------------------------------
    _addShortcutRow(group, settings, key, title, subtitle, parentWindow) {
        const row = new Adw.ActionRow({ title, subtitle: subtitle || '', activatable: true });
        group.add(row);

        const label = new Gtk.ShortcutLabel({
            accelerator: settings.get_strv(key)[0] || '',
            disabled_text: _('사용 안 함'),
            valign: Gtk.Align.CENTER
        });
        row.add_suffix(label);

        const sync = () => { label.set_accelerator(settings.get_strv(key)[0] || ''); };
        const changedId = settings.connect(`changed::${key}`, sync);
        row.connect('destroy', () => settings.disconnect(changedId));

        row.connect('activated', () => {
            const others = ['shortcut-normal', 'shortcut-normal-reverse', 'shortcut-register-userdict']
                .filter(k => k !== key);
            this._captureShortcut(parentWindow, title, accel => {
                settings.set_strv(key, accel ? [accel] : []);
            }, accel => {
                // 같은 조합을 쓰는 다른 단축키가 있으면 그 이름을 돌려준다.
                const k = others.find(o => settings.get_strv(o).includes(accel));
                return k ? (SHORTCUT_NAMES[k]?.() ?? k) : null;
            });
        });

        const resetBtn = new Gtk.Button({
            icon_name: 'edit-undo-symbolic',
            tooltip_text: _('기본값 복원'),
            valign: Gtk.Align.CENTER,
            css_classes: ['flat']
        });
        resetBtn.connect('clicked', () => settings.reset(key));
        row.add_suffix(resetBtn);
    }

    /**
     * 키 캡처 대화상자. 다음에 누른 조합을 accelerator 문자열로 `onDone` 에 넘긴다.
     * Esc = 취소, Backspace = 사용 안 함(빈 문자열). 마우스만 쓰는 사용자를 위해
     * [취소]·[사용 안 함] 버튼도 둔다. 수정키(Ctrl·Alt·Super) 없는 조합은 받지 않는다 —
     * 맨 글쇠를 Shell 전역 단축키로 잡으면 타자 자체가 막힌다.
     */
    _captureShortcut(parentWindow, title, onDone, isTaken = null) {
        const dialog = new Adw.Window({
            modal: true,
            transient_for: parentWindow,
            default_width: 380,
            title: _('단축키 지정'),
            resizable: false,
            destroy_with_parent: true,
        });
        if (parentWindow.has_css_class('unim-prefs'))
            dialog.add_css_class('unim-prefs');

        const box = new Gtk.Box({
            orientation: Gtk.Orientation.VERTICAL,
            spacing: 12,
            margin_top: 24, margin_bottom: 20, margin_start: 24, margin_end: 24,
        });
        box.append(new Gtk.Label({ label: title, css_classes: ['title-3'], xalign: 0 }));
        const prompt = new Gtk.Label({
            label: _('새 단축키를 누르세요.'),
            xalign: 0, wrap: true,
        });
        box.append(prompt);
        const hint = new Gtk.Label({
            label: _('Esc: 취소 · Backspace: 사용 안 함'),
            xalign: 0, wrap: true, css_classes: ['dim-label', 'caption'],
        });
        box.append(hint);

        const buttons = new Gtk.Box({
            orientation: Gtk.Orientation.HORIZONTAL, spacing: 8,
            halign: Gtk.Align.END, margin_top: 8,
        });
        // 이 대화상자는 키를 받는 곳이라 버튼이 Space·Enter 를 먹으면 안 된다 — 버튼은 마우스 전용이고
        // 키보드는 Esc(취소)·Backspace(사용 안 함)로 쓴다.
        const cancelBtn = new Gtk.Button({ label: _('취소'), focusable: false });
        const disableBtn = new Gtk.Button({ label: _('사용 안 함'), focusable: false });
        cancelBtn.connect('clicked', () => dialog.close());
        disableBtn.connect('clicked', () => { onDone(''); dialog.close(); });
        buttons.append(cancelBtn);
        buttons.append(disableBtn);
        box.append(buttons);

        const toolbar = new Adw.ToolbarView({ content: box });
        toolbar.add_top_bar(new Adw.HeaderBar({ show_end_title_buttons: false, show_start_title_buttons: false }));
        dialog.set_content(toolbar);

        // CAPTURE 단계: 포커스된 위젯(버튼 등)보다 먼저 키를 받아야 Space·Enter·Tab 도 조합으로 잡힌다.
        const keys = new Gtk.EventControllerKey();
        keys.set_propagation_phase(Gtk.PropagationPhase.CAPTURE);
        keys.connect('key-pressed', (ctl, keyval, keycode, state) => {
            const mods = state & Gtk.accelerator_get_default_mod_mask();
            // 수정키만 눌린 중간 상태는 무시한다.
            const ev = ctl.get_current_event();
            if (ev?.is_modifier?.() ?? /^(Shift|Control|Alt|Super|Meta|Hyper|ISO_|Caps_Lock|Num_Lock|Scroll_Lock|Mode_switch)/.test(Gdk.keyval_name(keyval) || ''))
                return Gdk.EVENT_PROPAGATE;
            if (mods === 0 && keyval === Gdk.KEY_Escape) {
                dialog.close();
                return Gdk.EVENT_STOP;
            }
            if (mods === 0 && keyval === Gdk.KEY_BackSpace) {
                onDone('');
                dialog.close();
                return Gdk.EVENT_STOP;
            }
            const needed = Gdk.ModifierType.CONTROL_MASK | Gdk.ModifierType.ALT_MASK
                | Gdk.ModifierType.SUPER_MASK;
            if ((mods & needed) === 0) {
                prompt.set_label(_('Ctrl, Alt, Super 중 하나를 함께 눌러 주세요.'));
                return Gdk.EVENT_STOP;
            }
            // Shift 로 바뀐 글쇠(!, K 등)가 아니라 수정키 없이 누른 기본 글쇠로 이름을 만든다.
            // 키보드 그룹(레이아웃)은 눌린 이벤트의 것을 쓴다.
            let base = keyval;
            const [ok, unshifted] = dialog.get_display().translate_key(keycode, 0, ctl.get_group());
            if (ok && unshifted) base = unshifted;
            const lower = Gdk.keyval_to_lower(base);
            if (!Gtk.accelerator_valid(lower, mods)) {
                prompt.set_label(_('이 조합은 쓸 수 없습니다. 다른 조합을 눌러 주세요.'));
                return Gdk.EVENT_STOP;
            }
            const accel = Gtk.accelerator_name(lower, mods);
            const other = isTaken?.(accel);
            if (other) {
                prompt.set_label(_('이미 다른 단축키에서 쓰는 조합입니다: %s').replace('%s', other));
                return Gdk.EVENT_STOP;
            }
            onDone(accel);
            dialog.close();
            return Gdk.EVENT_STOP;
        });
        dialog.add_controller(keys);

        // Wayland: 컴포지터 단축키(UNIM 자신의 <Super>k 포함)가 대화상자 입력을 가로채지 않게 한다.
        // 지원하지 않는 환경에서는 조용히 넘어간다(Super 단독 등 시스템이 남기는 키는 그대로 시스템이 쓴다).
        dialog.connect('map', () => {
            try { dialog.get_surface()?.inhibit_system_shortcuts?.(null); } catch (e) { /* 미지원 */ }
        });
        dialog.connect('close-request', () => {
            try { dialog.get_surface()?.restore_system_shortcuts?.(); } catch (e) { /* 미지원 */ }
            return false;
        });
        dialog.present();
    }
}
