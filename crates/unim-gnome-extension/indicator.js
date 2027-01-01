/**
 * UNIM Status Indicator for GNOME Shell Panel
 * 
 * 상태 표시 패널 버튼 - DBus를 통해 한/영 상태를 실시간으로 표시합니다.
 * 기존 unim-indicator의 트레이 메뉴 기능을 GNOME Shell 네이티브로 구현합니다.
 */

import GLib from 'gi://GLib';
import Gio from 'gi://Gio';
import GObject from 'gi://GObject';
import St from 'gi://St';
import Clutter from 'gi://Clutter';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import { gettext as _ } from 'resource:///org/gnome/shell/extensions/extension.js';
import { unimLog, unimError } from './logging.js';
import { voiceToggle } from './voice_settings.js';
import { QuickSelect } from './quick_select.js';
import { restartAll, restartInfo } from './upgrade.js';

/** 메뉴 색상 모드 판정에 쓰는 GSettings (GNOME 기본 스키마) */
const DESKTOP_INTERFACE_SCHEMA = 'org.gnome.desktop.interface';
const A11Y_INTERFACE_SCHEMA = 'org.gnome.desktop.a11y.interface';

/** DBus 서비스 정보 */
const UNIM_BUS_NAME = 'org.atit.unim.InputMethod';
const UNIM_OBJECT_PATH = '/org/atit/unim/InputMethod';
const UNIM_INTERFACE = 'org.atit.unim.InputMethod';

/**
 * UNIM Panel Indicator
 * 
 * 상단 패널에 표시되는 한/영 상태 인디케이터
 */
export const UnimIndicator = GObject.registerClass(
class UnimIndicator extends PanelMenu.Button {
    _init(extension) {
        super._init(0.0, 'UNIM Indicator', false);
        
        this._extension = extension;
        this._settings = extension.getSettings();
        this._dbusProxy = null;
        this._dbusSignalId = 0;
        this._nameWatcherId = 0;
        this._isKorean = true;
        this._connected = false;
        this._inputActive = false;
        // IME 경로(Clutter.InputMethod)가 실제로 돌고 있는가. 아니면 포커스 기반 "입력 대기"
        // 판정을 쓸 수 없으므로 데몬 연결 상태와 모드만 보인다(extension.js 가 설정한다).
        this._imeEnabled = false;
        // 데몬 AutoTypeFix 마스터 스위치(config 키 auto_typefix). null = 아직 모름.
        this._atfEnabled = null;
        this._atfSeq = 0;         // 요청 세대. 늦게 온 옛 응답을 버린다
        this._atfPending = false; // SetConfig 진행 중(연타 방지)
        this._cancellable = new Gio.Cancellable();
        this._appCheckedAt = 0;
        this._destroyed = false;
        this._activateTimeoutId = 0;
        this._reconnectTimeoutId = 0;

        // GNOME 50+: PanelMenu.Button 이 vfunc_event 대신 ClickGesture(누를 때 menu.toggle)로
        // 메뉴를 연다 — super.vfunc_event 가 없어 매 이벤트 JS ERROR, 왼쪽 클릭 한/영 전환도
        // 메뉴와 같이 열렸다. 그 제스처를 끄고, 버튼을 보고 전환/메뉴를 고르는 제스처로 바꾼다.
        const ClickGesture = Clutter.ClickGesture; // api-check: allow — GNOME 50+ 전용, 아래에서 존재 확인
        if (this._clickGesture && ClickGesture) {
            this._clickGesture.set_enabled(false);
            this._panelGesture = new ClickGesture();
            this._panelGesture.set_recognize_on_press(true);
            this._panelGesture.connect('recognize', gesture => {
                if (this._isToggleClick(gesture.get_button())) {
                    // 데몬이 없으면 전환할 수 없으니 메뉴를 열어 상태와 "다시 연결"을 보인다.
                    if (this._connected)
                        this._setMode(!this._isKorean);
                    else
                        this.menu?.toggle();
                } else {
                    this.menu?.toggle();
                }
            });
            this.add_action(this._panelGesture);
        }

        // 확장 디렉토리 경로 (아이콘 로드용)
        this._extensionPath = extension.path;
        
        // 패널 버튼 - 박스로 구성 (아이콘)
        this._box = new St.BoxLayout({ style_class: 'panel-status-menu-box' });
        
        // 아이콘 위젯 생성
        this._icon = new St.Icon({
            style_class: 'unim-indicator-icon system-status-icon',
            y_align: Clutter.ActorAlign.CENTER
        });
        this._box.add_child(this._icon);
        
        this.add_child(this._box);
        
        // 초기 아이콘 설정
        this._updateIcon();
        
        // 팝업 메뉴 생성
        this._buildMenu();

        // 메뉴에 UNIM 디자인 토큰 적용 (다크/라이트·고대비는 GNOME 설정을 따른다)
        this._bindMenuTheme();
        
        // DBus 서비스 감시 시작
        this._watchDbusService();
        
        unimLog('INDICATOR', ' Panel indicator initialized');
    }

    /**
     * 패널 아이콘 클릭 처리.
     * panel-click-action = 'toggle-mode' 이면 왼쪽 클릭으로 한/영 전환,
     * 오른쪽 클릭은 기본 동작(메뉴 표시)을 유지한다.
     * 'menu' 설정이면 GNOME 기본 동작(왼쪽 클릭도 메뉴).
     */
    vfunc_event(event) {
        // GNOME 50+ 는 _panelGesture 가 처리한다(위 _init). 부모에 vfunc_event 가 없다.
        if (this._panelGesture)
            return Clutter.EVENT_PROPAGATE;
        // 연결돼 있을 때만 한/영 전환을 가로챈다. 연결이 없으면 부모(메뉴 열기)에 맡긴다.
        if (event.type() === Clutter.EventType.BUTTON_PRESS && this._isToggleClick(event.get_button())
            && this._connected) {
            this._setMode(!this._isKorean);
            return Clutter.EVENT_STOP;
        }
        return super.vfunc_event(event);
    }

    /** panel-click-action = 'toggle-mode' 에서 왼쪽 버튼이면 한/영 전환 클릭이다. */
    _isToggleClick(button) {
        return this._settings.get_string('panel-click-action') === 'toggle-mode'
            && button === Clutter.BUTTON_PRIMARY;
    }

    _buildMenu() {
        // === 상태 표시 헤더 ===
        this._headerItem = new PopupMenu.PopupMenuItem('', { reactive: false });
        this._headerItem.add_style_class_name('unim-menu-header');
        this.menu.addMenuItem(this._headerItem);

        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());

        // === 입력 모드 선택 ===
        this._koreanItem = new PopupMenu.PopupMenuItem(_('한국어 모드 (Korean)'));
        this._koreanItem.connect('activate', () => this._setMode(true));
        this.menu.addMenuItem(this._koreanItem);

        this._englishItem = new PopupMenu.PopupMenuItem(_('영어 모드 (English)'));
        this._englishItem.connect('activate', () => this._setMode(false));
        this.menu.addMenuItem(this._englishItem);

        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());

        // === 자동 오타 교정 (데몬 config 가 원본, 메뉴를 열 때마다 다시 읽는다) ===
        this._atfItem = new PopupMenu.PopupMenuItem(_('자동 오타 교정 (AutoTypeFix)'));
        this._atfItem.connect('activate', () => this._toggleAutoTypeFix());
        this.menu.addMenuItem(this._atfItem);

        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());

        // === 자판·음성 모델 빠른 선택 (메뉴를 열 때마다 다시 읽는다. 뒤에 구분선이 붙는다) ===
        this._quickSelect = new QuickSelect(this.menu);

        // === UNIM 설정 앱 (unim-settings) ===
        const unimSettingsItem = new PopupMenu.PopupMenuItem(_('UNIM 설정 (Settings)...'));
        unimSettingsItem.connect('activate', () => this._openUnimSettings());
        this.menu.addMenuItem(unimSettingsItem);

        // === GNOME 확장 설정 ===
        const extSettingsItem = new PopupMenu.PopupMenuItem(_('GNOME 확장 설정 (Extension)...'));
        extSettingsItem.connect('activate', () => this._openExtensionSettings());
        this.menu.addMenuItem(extSettingsItem);

        // === 음성 입력 켜기/끄기: unim-voice 가 설치된 빌드에서만 보인다 ===
        // 음성 설정 화면은 UNIM 설정 앱(unim-settings)의 「음성 입력」 쪽에 있다.
        this._voiceItem = new PopupMenu.PopupMenuItem(_('음성 입력 켜기/끄기 (Voice)'));
        this._voiceItem.connect('activate', () => voiceToggle());
        this.menu.addMenuItem(this._voiceItem);

        // === 부속 앱: 실행 파일이 있을 때만 보인다 (메뉴를 열 때 다시 확인) ===
        this._appItems = [];
        for (const [label, program, ...args] of [
            [_('키맵 스튜디오 (Keymap Studio)...'), 'unim-keymap-studio'],
            [_('타자 연습 (Typing Practice)...'), 'unim-typing-practice'],
            [_('화면 키보드 (On-Screen Keyboard)'), 'unim-osk', '--toggle'],
        ]) {
            const item = new PopupMenu.PopupMenuItem(label);
            item.connect('activate', () => this._launchProgram(program, ...args));
            this.menu.addMenuItem(item);
            this._appItems.push({ item, program });
        }

        // === 오프라인 사용자 매뉴얼 ===
        const helpItem = new PopupMenu.PopupMenuItem(_('도움말 (Help)'));
        helpItem.connect('activate', () => this._openHelp());
        this.menu.addMenuItem(helpItem);

        // === 확장·데몬·팝업·음성을 모두 다시 시작. 새 판이 깔려 있으면 그 판으로 바뀐다 ===
        this._restartItem = new PopupMenu.PopupMenuItem('');
        this._restartItem.connect('activate', () =>
            restartAll(this._extension.uuid).catch(e => {
                unimError('INDICATOR', ` 다시 시작 실패: ${e.message}`);
                Main.notifyError('UNIM', _('UNIM 을 다시 시작하지 못했습니다.'));
            }));
        this.menu.addMenuItem(this._restartItem);

        // === 데몬 다시 연결: 연결이 없을 때만 보인다 ===
        this._reconnectSeparator = new PopupMenu.PopupSeparatorMenuItem();
        this.menu.addMenuItem(this._reconnectSeparator);
        this._reconnectItem = new PopupMenu.PopupMenuItem(_('UNIM 데몬 다시 연결 (Reconnect)'));
        this._reconnectItem.connect('activate', () => this._reconnectDaemon());
        this.menu.addMenuItem(this._reconnectItem);

        // 메뉴를 열 때: 데몬 값(AutoTypeFix)을 다시 읽고 부속 앱 설치 여부를 확인한다.
        this.menu.connect('open-state-changed', (_menu, open) => {
            if (!open || this._destroyed) return;
            this._refreshAutoTypeFix();
            this._quickSelect.refresh(this._connected ? this._dbusProxy : null);
            this._refreshAppItems();
            this._refreshRestartItem();
        });
        this._refreshAppItems();
        this._refreshRestartItem();

        // 초기 메뉴 상태 업데이트
        this._updateMenuItems();
    }

    /**
     * 부속 앱 실행 파일 유무로 항목을 보이거나 숨긴다. PATH 탐색은 동기 stat 이라
     * 메뉴를 열 때마다 하지 않고 30초에 한 번만 다시 확인한다.
     */
    _refreshAppItems() {
        const now = GLib.get_monotonic_time();
        if (this._appCheckedAt && now - this._appCheckedAt < 30 * GLib.USEC_PER_SEC)
            return;
        this._appCheckedAt = now;
        this._voiceItem.visible = GLib.find_program_in_path('unim-voice') !== null;
        for (const { item, program } of this._appItems)
            item.visible = GLib.find_program_in_path(program) !== null;
    }

    /** 새 판이 깔려 있으면 「다시 시작」 이름에 적는다. 적재기 없이 올린 개발용 설치에서는 숨긴다. */
    _refreshRestartItem() {
        const info = restartInfo(this._extension.uuid);
        this._restartItem.visible = info !== null;
        this._restartItem.label.text = info?.newVersion
            ? _('UNIM 다시 시작 (새 판으로 바꾸기)') : _('UNIM 다시 시작 (Restart)');
    }

    /** 상태 문구·색 클래스·접근성 이름을 현재 상태에서 정한다. */
    _stateInfo() {
        if (!this._connected)
            return { state: 'warn', text: _('UNIM 데몬 연결 안 됨') };
        // IME 경로가 돌 때만 포커스 기반 "입력 대기" 가 의미 있다.
        if (this._imeEnabled && !this._inputActive)
            return { state: 'idle', text: _('입력 대기 중') };
        return { state: 'ok', text: this._isKorean ? _('한국어 모드') : _('영어 모드') };
    }

    _updateMenuItems() {
        // 헤더 업데이트 (글자색은 상태 클래스가 정한다 — stylesheet.css)
        const { state, text } = this._stateInfo();
        this._headerItem.label.set_text(text);
        for (const name of ['ok', 'warn', 'idle'])
            this._headerItem.remove_style_class_name(`unim-state-${name}`);
        this._headerItem.add_style_class_name(`unim-state-${state}`);

        // 스크린리더가 패널 버튼에서 현재 상태를 읽게 한다.
        this.accessible_name = _('UNIM: %s').replace('%s', text);

        // 연결 전에는 모드를 알 수 없으므로 체크를 숨기고 항목을 잠근다.
        const known = this._connected;
        this._setModeItemSelected(this._koreanItem, known && this._isKorean);
        this._setModeItemSelected(this._englishItem, known && !this._isKorean);
        this._koreanItem.setSensitive(known);
        this._englishItem.setSensitive(known);

        // 자동 오타 교정: 데몬 값을 아는 동안만 체크를 보인다.
        this._atfItem.setSensitive(known && this._atfEnabled !== null && !this._atfPending);
        this._atfItem.setOrnament(known && this._atfEnabled === true
            ? PopupMenu.Ornament.CHECK : PopupMenu.Ornament.NONE);

        // 다시 연결: 연결이 없을 때만 보인다.
        this._reconnectItem.visible = !this._connected;
        this._reconnectSeparator.visible = !this._connected;
    }

    /**
     * 데몬에서 AutoTypeFix 마스터 스위치 값을 읽는다(비동기). 데몬 값이 원본이다.
     * 요청마다 세대 번호를 붙여, 더 새로운 요청이 나간 뒤 도착한 옛 응답과
     * 프록시가 바뀐 뒤의 응답은 버린다.
     */
    _refreshAutoTypeFix() {
        const proxy = this._dbusProxy;
        if (!proxy || !this._connected) {
            this._atfSeq++;
            this._atfEnabled = null;
            this._updateMenuItems();
            return;
        }
        const seq = ++this._atfSeq;
        proxy.call('GetConfig', new GLib.Variant('(s)', ['auto_typefix']),
            Gio.DBusCallFlags.NONE, 1000, this._cancellable, (source, res) => {
                let value = null;
                try {
                    const [v] = source.call_finish(res).deep_unpack();
                    value = v === 'true';
                } catch (e) {
                    if (e.matches?.(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED)) return;
                    unimLog('INDICATOR', ` GetConfig(auto_typefix) 실패: ${e.message}`);
                }
                if (this._destroyed || seq !== this._atfSeq || source !== this._dbusProxy || !this._connected)
                    return;
                this._atfEnabled = value;
                this._updateMenuItems();
            });
    }

    _toggleAutoTypeFix() {
        const proxy = this._dbusProxy;
        if (!proxy || !this._connected || this._atfPending)
            return;
        // 값을 모르면(읽기 전이거나 실패) 뒤집지 않는다. 항목이 잠겨 있어 여기 오지 않지만 방어한다.
        if (this._atfEnabled === null) {
            this._refreshAutoTypeFix();
            return;
        }
        const next = !this._atfEnabled;
        this._atfPending = true;
        this._atfSeq++; // 진행 중이던 읽기 응답은 이 쓰기보다 옛 값이다
        this._updateMenuItems();
        proxy.call('SetConfig',
            new GLib.Variant('(ss)', ['auto_typefix', next ? 'true' : 'false']),
            Gio.DBusCallFlags.NONE, 2000, this._cancellable, (source, res) => {
                let failed = false;
                try {
                    source.call_finish(res);
                } catch (e) {
                    if (e.matches?.(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED)) return;
                    failed = true;
                    unimError('INDICATOR', ` SetConfig(auto_typefix) 실패: ${e.message}`);
                }
                if (this._destroyed) return;
                this._atfPending = false;
                if (failed)
                    Main.notify('UNIM', _('자동 오타 교정 설정을 바꾸지 못했습니다.'));
                // 결과는 낙관적으로 믿지 않고 데몬 값을 다시 읽는다.
                this._refreshAutoTypeFix();
            });
    }

    /** 데몬 자동 활성화를 다시 시도한다. 잠시 뒤에도 연결이 없으면 알린다. */
    _reconnectDaemon() {
        this._tryActivateDaemon();
        if (this._reconnectTimeoutId)
            GLib.Source.remove(this._reconnectTimeoutId);
        this._reconnectTimeoutId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 2500, () => {
            this._reconnectTimeoutId = 0;
            if (!this._connected)
                Main.notify('UNIM', _('UNIM 데몬에 연결하지 못했습니다.'));
            return GLib.SOURCE_REMOVE;
        });
    }

    /** 부속 앱을 띄운다. 실패하면 알린다. */
    _launchProgram(program, ...args) {
        try {
            GLib.spawn_async(null, [program, ...args], null, GLib.SpawnFlags.SEARCH_PATH, null);
        } catch (e) {
            unimError('INDICATOR', ` ${program} 실행 실패: ${e.message}`);
            Main.notify('UNIM', _('프로그램을 실행하지 못했습니다: %s').replace('%s', program));
        }
    }

    /**
     * IME 경로(Clutter.InputMethod) 사용 여부 설정. 꺼져 있으면 포커스 기반 판정 없이
     * 데몬 연결 상태와 모드만 보인다. extension.js 가 IME 를 켜고 끌 때 부른다.
     * @param {boolean} enabled
     */
    setImeEnabled(enabled) {
        if (this._imeEnabled === enabled) return;
        this._imeEnabled = enabled;
        this._updateIcon();
        this._updateMenuItems();
    }

    _setModeItemSelected(item, selected) {
        item.setOrnament(selected ? PopupMenu.Ornament.CHECK : PopupMenu.Ornament.NONE);
        if (selected)
            item.add_style_class_name('unim-menu-selected');
        else
            item.remove_style_class_name('unim-menu-selected');
    }

    /**
     * 메뉴에 `.unim-menu`(토큰 적용) / `.unim-light`(라이트 변형) 클래스를 맞춘다.
     * 모양은 stylesheet.css 가 정하고, 여기서는 클래스만 토글한다.
     *  - 라이트/다크: org.gnome.desktop.interface color-scheme (prefer-dark 만 다크,
     *    default·prefer-light 는 라이트). Shell 45~50 모두에 있는 키다.
     *  - 고대비: org.gnome.desktop.a11y.interface high-contrast 가 켜져 있으면 토큰을
     *    입히지 않고 GNOME 고대비 테마 그대로 둔다(접근성 우선).
     * 스키마·키가 없는 환경에서는 다크 토큰으로 둔다.
     */
    _bindMenuTheme() {
        this._themeSettings = [];
        const source = Gio.SettingsSchemaSource.get_default();
        const watch = (schemaId, key) => {
            const schema = source?.lookup(schemaId, true);
            if (!schema || !schema.has_key(key))
                return null;
            const settings = new Gio.Settings({ settings_schema: schema });
            const id = settings.connect(`changed::${key}`, () => this._applyMenuTheme());
            this._themeSettings.push({ settings, id });
            return settings;
        };
        this._ifaceSettings = watch(DESKTOP_INTERFACE_SCHEMA, 'color-scheme');
        this._a11ySettings = watch(A11Y_INTERFACE_SCHEMA, 'high-contrast');
        this._applyMenuTheme();
    }

    _applyMenuTheme() {
        const actor = this.menu?.actor;
        if (!actor)
            return;
        const highContrast = this._a11ySettings?.get_boolean('high-contrast') ?? false;
        if (highContrast) {
            actor.remove_style_class_name('unim-menu');
            actor.remove_style_class_name('unim-light');
            return;
        }
        actor.add_style_class_name('unim-menu');
        // 설정을 못 읽는 환경(scheme === undefined)은 다크 토큰으로 둔다.
        const scheme = this._ifaceSettings?.get_string('color-scheme');
        const dark = scheme === undefined || scheme === 'prefer-dark';
        if (dark)
            actor.remove_style_class_name('unim-light');
        else
            actor.add_style_class_name('unim-light');
    }

    /**
     * 입력 활성 상태 설정 (포커스 있는 입력 필드가 있을 때)
     * @param {boolean} active
     */
    setInputActive(active) {
        if (this._inputActive === active) return;
        this._inputActive = active;
        this._updateIcon();
        this._updateMenuItems();
    }

    _updateIcon() {
        let iconName;
        let styleClass = 'unim-indicator-icon system-status-icon';

        // IME 경로가 없으면(꺼짐·X11) 포커스 판정이 없으므로 연결만 되어 있으면 모드를 보인다.
        if (this._connected && (this._inputActive || !this._imeEnabled)) {
            // 연결됨 + 입력 포커스 있음 → 한/영 상태 표시
            iconName = this._isKorean ? 'unim-korean' : 'unim-english';
            styleClass += this._isKorean ? ' hangul-mode' : ' english-mode';
        } else {
            // 연결 안됨 또는 입력 포커스 없음 → 비활성(금지) 상태
            iconName = 'unim-disabled';
            styleClass += ' disconnected-mode';
        }
        
        // 확장 디렉토리의 icons 폴더에서 SVG 로드
        const iconPath = GLib.build_filenamev([this._extensionPath, 'icons', `${iconName}.svg`]);
        const iconFile = Gio.File.new_for_path(iconPath);
        
        if (iconFile.query_exists(null)) {
            const gicon = Gio.FileIcon.new(iconFile);
            this._icon.set_gicon(gicon);
        } else {
            // 아이콘 파일이 없으면 시스템 아이콘 사용
            this._icon.set_icon_name(iconName);
        }
        
        this._icon.set_style_class_name(styleClass);
    }
    
    /**
     * DBus 서비스 감시 시작
     * 
     * Gio.DBus.watch_name()을 사용하여 unim-daemon 서비스의 등장/소멸을 감시합니다.
     * 데몬이 시작되면 자동으로 연결하고, 종료되면 UI를 업데이트합니다.
     */
    _watchDbusService() {
        this._nameWatcherId = Gio.DBus.watch_name(
            Gio.BusType.SESSION,
            UNIM_BUS_NAME,
            Gio.BusNameWatcherFlags.NONE,
            this._onServiceAppeared.bind(this),
            this._onServiceVanished.bind(this)
        );
        unimLog('INDICATOR', ' Started watching DBus service');
        
        // DBus Activation: 프록시 생성 시도로 데몬 자동 시작 트리거
        this._activateTimeoutId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, () => {
            this._activateTimeoutId = 0;
            this._tryActivateDaemon();
            return GLib.SOURCE_REMOVE;
        });
    }
    
    /**
     * DBus Activation을 통해 데몬 시작을 시도합니다.
     * 
     * 데몬이 실행 중이지 않으면 DBus 서비스 파일에 의해 자동으로 시작됩니다.
     */
    _tryActivateDaemon() {
        unimLog('INDICATOR', ' Attempting DBus activation...');
        try {
            Gio.DBusProxy.new_for_bus(
                Gio.BusType.SESSION,
                Gio.DBusProxyFlags.NONE,
                null,
                UNIM_BUS_NAME,
                UNIM_OBJECT_PATH,
                UNIM_INTERFACE,
                null,
                (source, result) => {
                    try {
                        const proxy = Gio.DBusProxy.new_for_bus_finish(result);
                        if (proxy) {
                            unimLog('INDICATOR', ' DBus activation successful');
                        }
                    } catch (e) {
                        unimLog('INDICATOR', ` DBus activation attempt: ${e.message}`);
                    }
                }
            );
        } catch (e) {
            unimLog('INDICATOR', ` DBus activation failed: ${e.message}`);
        }
    }
    
    /**
     * DBus 서비스 등장 시 호출
     */
    _onServiceAppeared(connection, name, nameOwner) {
        unimLog('INDICATOR', ` DBus service appeared: ${name} (owner: ${nameOwner})`);
        this._setupDbusProxy();
        // 처음 연결에 실패했던 확장 쪽 D-Bus 세션·IME 경로도 이때 다시 세운다.
        try {
            this._extension.ensureDaemonSession?.();
        } catch (e) {
            unimError('INDICATOR', ` ensureDaemonSession 실패: ${e.message}`);
        }
    }
    
    /**
     * DBus 서비스 소멸 시 호출
     */
    _onServiceVanished(connection, name) {
        unimLog('INDICATOR', ` DBus service vanished: ${name}`);
        
        // 기존 프록시 정리
        if (this._dbusProxy && this._dbusSignalId > 0) {
            this._dbusProxy.disconnect(this._dbusSignalId);
            this._dbusSignalId = 0;
        }
        this._dbusProxy = null;
        this._connected = false;
        this._atfEnabled = null; // 끊긴 동안 값이 바뀔 수 있다
        this._atfSeq++;
        this._atfPending = false;
        this._quickSelect.refresh(null);
        
        // UI 업데이트 (연결 안됨 상태 표시)
        this._updateIcon();
        this._updateMenuItems();
    }
    
    /**
     * DBus 프록시 설정 및 시그널 연결
     */
    _setupDbusProxy() {
        try {
            this._dbusProxy = Gio.DBusProxy.new_for_bus_sync(
                Gio.BusType.SESSION,
                Gio.DBusProxyFlags.NONE,
                null,
                UNIM_BUS_NAME,
                UNIM_OBJECT_PATH,
                UNIM_INTERFACE,
                null
            );
            
            if (this._dbusProxy) {
                // 시그널 연결
                this._dbusSignalId = this._dbusProxy.connect('g-signal', 
                    (proxy, senderName, signalName, parameters) => {
                        if (signalName === 'GlobalModeChanged') {
                            const [isKorean] = parameters.deep_unpack();
                            this._onModeChanged(isKorean);
                        }
                    }
                );
                
                this._connected = true;
                unimLog('INDICATOR', ' DBus proxy connected');
                this._refreshAutoTypeFix();
                this._quickSelect.refresh(this._dbusProxy);
                
                // 초기 상태 조회
                this._fetchInitialMode();
            }
        } catch (e) {
            unimLog('INDICATOR', ` DBus proxy setup failed: ${e.message}`);
            this._connected = false;
            this._updateIcon();
            this._updateMenuItems();
        }
    }
    
    _fetchInitialMode() {
        try {
            const result = this._dbusProxy.call_sync(
                'GetGlobalMode',
                null,
                Gio.DBusCallFlags.NONE,
                -1,
                null
            );
            
            if (result) {
                const [isKorean] = result.deep_unpack();
                this._onModeChanged(isKorean);
            }
        } catch (e) {
            unimLog('INDICATOR', ` GetGlobalMode failed: ${e.message}`);
        }
    }
    
    _onModeChanged(isKorean) {
        this._isKorean = isKorean;
        this._updateIcon();
        this._updateMenuItems();
        unimLog('INDICATOR', ` Mode changed: ${isKorean ? 'Korean' : 'English'}`);
    }
    
    _setMode(isKorean) {
        if (!this._dbusProxy || !this._connected) {
            Main.notify('UNIM', _('UNIM 데몬이 실행 중이지 않습니다.'));
            return;
        }
        
        try {
            this._dbusProxy.call_sync(
                'SetGlobalMode',
                new GLib.Variant('(b)', [isKorean]),
                Gio.DBusCallFlags.NONE,
                -1,
                null
            );
        } catch (e) {
            unimError('INDICATOR', ` SetGlobalMode failed: ${e.message}`);
        }
    }
    

    
    _openExtensionSettings() {
        try {
            this._extension.openPreferences();
        } catch (e) {
            unimError('INDICATOR', ` Failed to open extension settings: ${e.message}`);
            Main.notify('UNIM', _('확장 설정 창을 열지 못했습니다.'));
        }
    }

    /**
     * UNIM 메인 설정 앱(unim-settings) 실행.
     * GNOME 확장 설정창과는 별도로, config.json을 편집하는 단일 창구.
     */
    _openUnimSettings() {
        try {
            GLib.spawn_async(
                null,
                ['unim-settings'],
                null,
                GLib.SpawnFlags.SEARCH_PATH,
                null
            );
        } catch (e) {
            unimError('INDICATOR', ` Failed to launch unim-settings: ${e.message}`);
            Main.notify('UNIM', _('UNIM 설정 앱 실행 실패. 터미널에서 `unim-settings`를 직접 실행하세요.'));
        }
    }
    
    /**
     * OS UI 언어가 한국어인지 — 로케일 환경변수로 판정.
     * `LC_ALL` → `LC_MESSAGES` → `LANG` 순서로 첫 비어있지 않은 값을 채택하고,
     * `ko` 프리픽스면 한국어로 본다.
     *
     * ⚠️ Rust `unim_gui_common::help::ui_language_is_korean()` 과 **동일 계약**이다.
     * 한쪽만 고치면 같은 데스크톱에서 트레이와 확장이 서로 다른 언어의 매뉴얼을 연다.
     */
    _uiLanguageIsKorean() {
        for (const key of ['LC_ALL', 'LC_MESSAGES', 'LANG']) {
            const val = GLib.getenv(key);
            if (val) return val.startsWith('ko');
        }
        return false;
    }

    /**
     * 매뉴얼 HTML 후보 디렉터리 (우선순위 순).
     *
     * ⚠️ Rust `unim_gui_common::help::help_dir_candidates()` 의 순서를 복제한다.
     * 확장은 JS 라 해석기를 공유할 수 없으므로 **순서가 계약**이며, 한쪽만 바뀌면
     * 세 진입점(설정앱·트레이·확장)이 서로 다른 매뉴얼을 연다. 대응:
     *   Rust ①② `UNIM_DATADIR`(컴파일 타임 주입) → 아래 _installDataDir() (런타임 역산)
     *   Rust ③   /usr/share/unim/help
     *   Rust ④   /usr/local/share/unim/help
     *   Rust ⑤   개발 폴백 — Rust 는 실행 파일, 여기서는 확장 디렉터리의 조상에서 docs/help/
     *
     * Rust 와 동일하게 첫 등장 위치만 남긴다(우선순위 보존 + 중복 stat 제거).
     */
    _helpDirCandidates() {
        const dirs = [];
        const push = d => { if (!dirs.includes(d)) dirs.push(d); };

        const datadir = this._installDataDir();
        if (datadir) push(GLib.build_filenamev([datadir, 'unim', 'help']));
        push('/usr/share/unim/help');
        push('/usr/local/share/unim/help');

        let dir = this._installPath();
        while (dir && dir !== '/') {
            push(GLib.build_filenamev([dir, 'docs', 'help']));
            dir = GLib.path_get_dirname(dir);
        }
        return dirs;
    }

    /** 확장이 설치된 폴더. `_extension.path` 는 loader.js 가 실행용으로 떠 둔 사본이라 쓰지 않는다. */
    _installPath() {
        const ext = this._extension;
        return (ext && Main.extensionManager?.lookup(ext.uuid)?.path) ?? ext?.path ?? null;
    }

    /**
     * 이 확장이 설치된 위치에서 $(DATADIR) 를 역산한다.
     *
     * Rust 쪽은 build.rs 가 `UNIM_DATADIR` 을 컴파일 타임에 주입받지만 JS 에는 그런
     * 통로가 없다. 대신 Makefile 이 확장을
     * `$(DATADIR)/gnome-shell/extensions/$(UUID)` 에 설치하므로, 확장 경로에서 세 단계
     * 위가 곧 $(DATADIR) 다 — 비표준 PREFIX(`PREFIX=/opt`)에서도, 사용자 로컬 설치
     * (`~/.local/share/gnome-shell/extensions/...`)에서도 성립한다. 이게 없으면
     * Rust 진입점은 `/opt/share/unim/help` 를 여는데 확장만 매뉴얼을 못 찾는다.
     */
    _installDataDir() {
        let dir = this._installPath();
        // uuid → extensions → gnome-shell → DATADIR
        for (let i = 0; i < 3 && dir && dir !== '/'; i++) {
            dir = GLib.path_get_dirname(dir);
        }
        return dir && dir !== '/' ? dir : null;
    }

    /**
     * 오프라인 사용자 매뉴얼을 기본 브라우저로 연다.
     * 파일이 존재하는 첫 후보를 채택하고, 실패는 조용히 삼키지 않는다 —
     * 눌렀는데 아무 일도 안 일어나는 것이 사용자에게 가장 나쁜 결과다.
     */
    _openHelp() {
        const korean = this._uiLanguageIsKorean();
        // 파일명은 Makefile·MSI·도움말 생성기와 공유하는 고정 계약.
        const name = korean ? 'unim-help-ko.html' : 'unim-help-en.html';
        const path = this._helpDirCandidates()
            .map(d => GLib.build_filenamev([d, name]))
            .find(p => GLib.file_test(p, GLib.FileTest.IS_REGULAR));

        if (!path) {
            unimError('INDICATOR', ` Help file not found: ${name}`);
            Main.notify('UNIM', _('도움말 파일을 찾지 못했습니다. unim-common 패키지가 설치되어 있는지 확인해 주세요.'));
            return;
        }

        const uri = Gio.File.new_for_path(path).get_uri();

        // 1순위: 사용자의 기본 웹 브라우저(x-scheme-handler/https 핸들러).
        // launch_default_for_uri/xdg-open 은 file URI 를 text/html MIME 기본
        // 핸들러로 라우팅하는데, VS Code 계열 IDE(antigravity 등)가 text/html 을
        // 등록해 도움말이 IDE 로 열리는 사례가 실재한다(실사용 보고). 도움말은
        // "브라우저에서 보는 문서"이므로 기본 브라우저를 명시적으로 우선한다.
        // (Rust 공용 로직 unim_gui_common::help::open_in_default_browser 와 동일 계약)
        try {
            const browser = Gio.AppInfo.get_default_for_uri_scheme('https');
            if (browser && browser.launch_uris([uri], null)) return;
        } catch (e) {
            unimError('INDICATOR', ` default browser launch failed: ${e.message}`);
        }

        // 2순위: 종전 경로 — MIME 기본 핸들러 (브라우저 미설정 환경에서도 열리게).
        try {
            if (Gio.AppInfo.launch_default_for_uri(uri, null)) return;
            unimError('INDICATOR', ' launch_default_for_uri returned false; falling back to xdg-open');
        } catch (e) {
            unimError('INDICATOR', ` launch_default_for_uri failed: ${e.message}`);
        }

        // 기본 핸들러가 없거나 실패한 환경(포터블·최소 설치)을 위한 폴백.
        try {
            GLib.spawn_async(null, ['xdg-open', path], null, GLib.SpawnFlags.SEARCH_PATH, null);
        } catch (e) {
            unimError('INDICATOR', ` Failed to open help: ${e.message}`);
            Main.notify('UNIM', _('도움말을 열지 못했습니다.'));
        }
    }

    destroy() {
        this._destroyed = true;
        this._cancellable?.cancel();
        this._cancellable = null;
        this._quickSelect?.destroy();
        if (this._reconnectTimeoutId) {
            GLib.Source.remove(this._reconnectTimeoutId);
            this._reconnectTimeoutId = 0;
        }
        // DBus 이름 감시 정리
        if (this._nameWatcherId > 0) {
            Gio.DBus.unwatch_name(this._nameWatcherId);
            this._nameWatcherId = 0;
        }
        
        // DBus 프록시 정리
        if (this._dbusProxy && this._dbusSignalId > 0) {
            this._dbusProxy.disconnect(this._dbusSignalId);
            this._dbusSignalId = 0;
        }
        this._dbusProxy = null;

        // 메뉴 색상 모드 감시 정리 (GSettings 핸들러·참조 해제)
        for (const { settings, id } of this._themeSettings ?? [])
            settings.disconnect(id);
        this._themeSettings = [];
        this._ifaceSettings = null;
        this._a11ySettings = null;

        // 데몬 활성화 지연 호출이 destroy 뒤에 돌지 않게 한다
        if (this._activateTimeoutId) {
            GLib.Source.remove(this._activateTimeoutId);
            this._activateTimeoutId = 0;
        }

        super.destroy();
        unimLog('INDICATOR', ' Panel indicator destroyed');
    }
});
