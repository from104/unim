// UNIM GNOME 확장 — 패키지를 올린 뒤 로그인 없이 새 판으로 바꾸기 (loader.js 가 부른다)
//
// 확장과 데몬은 D-Bus 계약을 함께 쓰므로 따로 바꾸지 않는다. 데몬이 바뀌면 GTK·Qt 입력 모듈이나
// XIM 으로 데몬에 직접 붙은 앱은 그 앱을 다시 켤 때까지 한글이 끊긴다(모듈에 재연결이 없다).
// 그런 앱이 열려 있으면 바꾸지 않고 알림으로 묻는다.
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import St from 'gi://St';
import {bindtextdomain} from 'gettext';
import {gettext as _} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Config from 'resource:///org/gnome/shell/misc/config.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as MessageTray from 'resource:///org/gnome/shell/ui/messageTray.js';

const DAEMON = 'org.atit.unim.InputMethod';
const POPUP = 'org.atit.unim.PopupService';
const VOICE = 'org.atit.unim.Voice';

const IDLE_MS = 1500;          // 이만큼 입력이 없을 때 바꾼다(치던 글이 끊기지 않게)
const RETRY_MS = 1000;
const STOP_TIMEOUT_MS = 5000;

const IM_MODULE = /\/(im-unim|libim-unim|platforminputcontexts\/libunim)\.so/;

/** 이 세션에서 이미 물어본 판 — 잠금을 풀 때마다 되묻지 않는다. */
let askedFor = null;

const sleep = ms => new Promise(resolve => {
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
        resolve();
        return GLib.SOURCE_REMOVE;
    });
});

/** 세션 버스 호출. 서비스를 자동으로 띄우지 않는다. */
function call(dest, path, iface, method, params, timeoutMs = 5000) {
    return new Promise((resolve, reject) => {
        Gio.DBus.session.call(dest, path, iface, method, params, null,
            Gio.DBusCallFlags.NO_AUTO_START, timeoutMs, null, (conn, res) => {
                try {
                    resolve(conn.call_finish(res).recursiveUnpack());
                } catch (e) {
                    reject(e);
                }
            });
    });
}

const bus = (method, params) =>
    call('org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus', method, params);

/** 이름을 가진 프로세스가 옛 실행 파일로 돌고 있으면 그 PID, 아니면 0. */
async function stalePid(name) {
    try {
        const [pid] = await bus('GetConnectionUnixProcessID', new GLib.Variant('(s)', [name]));
        // 실행 파일이 바뀌면 커널이 링크 끝에 " (deleted)" 를 붙인다.
        return /\/unim-[^/]* \(deleted\)$/.test(GLib.file_read_link(`/proc/${pid}/exe`)) ? pid : 0;
    } catch {
        return 0;   // 떠 있지 않다
    }
}

/** 옛 프로세스를 끝내고 이름이 풀릴 때까지 기다린다. 끝내기 직전에 옛 프로세스가 맞는지 다시 본다. */
async function stopProcess(name) {
    const pid = await stalePid(name);
    if (!pid)
        return;
    Gio.Subprocess.new(['kill', String(pid)], Gio.SubprocessFlags.NONE);
    for (let waited = 0; waited < STOP_TIMEOUT_MS; waited += 100) {
        await sleep(100);
        try {
            // 끝나자마자 누가 불러 새 프로세스가 이름을 이어받았을 수도 있다.
            const [owner] = await bus('GetConnectionUnixProcessID', new GLib.Variant('(s)', [name]));
            if (owner !== pid)
                return;
        } catch {
            return;
        }
    }
    console.warn(`[unim-upgrade] ${name} (PID ${pid}) 이 끝나지 않아 강제로 끝냄`);
    if (await stalePid(name) === pid) {
        Gio.Subprocess.new(['kill', '-9', String(pid)], Gio.SubprocessFlags.NONE);
        await sleep(200);
    }
}

const startService = name => bus('StartServiceByName', new GLib.Variant('(su)', [name, 0]));

const DAEMON_PATH = '/org/atit/unim/InputMethod';

const setMode = korean =>
    call(DAEMON, DAEMON_PATH, DAEMON, 'SetGlobalMode', new GLib.Variant('(b)', [korean]), 1000);

/**
 * 데몬이 답할 때까지 기다린다. 이름을 막 얻은 순간에 온 요청은 답 없이 버려질 수 있는데,
 * 확장은 데몬을 동기로 부르므로 그대로 켜면 셸이 멈춘다. 한/영 상태를 돌려준다(못 들으면 null).
 */
async function waitDaemon() {
    for (let i = 0; i < 20; i++) {
        try {
            return (await call(DAEMON, DAEMON_PATH, DAEMON, 'GetGlobalMode', null, 250))[0];
        } catch {
            await sleep(50);
        }
    }
    console.warn('[unim-upgrade] 새 데몬이 답하지 않음');
    return null;
}

async function voiceBusy() {
    try {
        const [state] = await call(VOICE, '/org/atit/unim/Voice', 'org.freedesktop.DBus.Properties',
            'Get', new GLib.Variant('(ss)', [VOICE, 'State']));
        return state !== 'idle';
    } catch {
        return false;
    }
}

/** 데몬이 바뀌면 한글이 끊길 앱이 열려 있는가. */
function hasDirectClients() {
    const seen = new Set();
    for (const actor of global.get_window_actors()) {
        const win = actor.meta_window;
        if (!win)
            continue;
        if (win.get_client_type() === Meta.WindowClientType.X11)
            return true;   // XIM·GTK·Qt 중 무엇인지 밖에서 가리기 어렵다
        const pid = win.get_pid();
        if (pid <= 0 || seen.has(pid))
            continue;
        seen.add(pid);
        try {
            if (IM_MODULE.test(new TextDecoder().decode(GLib.file_get_contents(`/proc/${pid}/maps`)[1])))
                return true;
        } catch { /* 그새 끝났거나 볼 수 없는 프로세스 */ }
    }
    return false;
}

export class Upgrade {
    /**
     * @param {object} loader - loader.js 의 확장 객체
     * @param {string} path - 새 판 폴더
     */
    constructor(loader, path) {
        this._loader = loader;
        this._path = path;
        this._timer = 0;
        this._cancelled = false;
    }

    start() {
        this._schedule(false);
    }

    cancel() {
        this._cancelled = true;
        if (this._timer)
            GLib.source_remove(this._timer);
        this._timer = 0;
        if (this._source)
            askedFor = null;   // 답을 못 들었다(화면 잠금 등) — 다시 켜지면 다시 묻는다
        this._source?.destroy();
        this._source = null;
    }

    _schedule(confirmed) {
        if (this._cancelled || this._timer)
            return;
        this._timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, RETRY_MS, () => {
            this._timer = 0;
            this._run(confirmed).catch(e => logError(e, '[unim-upgrade]'));
            return GLib.SOURCE_REMOVE;
        });
    }

    async _run(confirmed) {
        const loader = this._loader;
        const version = loader.installedVersion();
        const [daemon, popup, voice] = await Promise.all([DAEMON, POPUP, VOICE].map(stalePid));
        if (version === loader.version && !daemon && !popup && !voice)
            return;

        if (daemon && !confirmed && hasDirectClients()) {
            if (!this._cancelled && askedFor !== version) {
                askedFor = version;
                this._ask();
            }
            return;
        }
        // 새 판을 읽지 못하면 여기서 끝나고 옛 판이 그대로 돈다.
        const mod = await loader.load(version);
        if (await this._busy()) {
            this._schedule(confirmed);
            return;
        }
        // 팝업·음성 서비스는 치는 데 지장이 없으니 먼저 끝낸다. 필요하면 D-Bus 가 새 판을 띄운다.
        if (voice)
            await stopProcess(VOICE);
        if (popup)
            await stopProcess(POPUP);
        if (await this._busy()) {
            this._schedule(confirmed);
            return;
        }

        // 새 데몬은 기본 상태로 시작하므로 한/영을 옮겨 준다. 데몬의 GetGlobalMode 는 한/영 키로
        // 바꾼 것을 모르니, 시그널로 따라가는 인디케이터의 값을 쓴다.
        const korean = loader._impl?._indicator?._isKorean;
        const swapped = await loader.swap(version, mod, () => this._cancelled, async () => {
            if (daemon) {
                await stopProcess(DAEMON);
                await startService(DAEMON);
                const now = await waitDaemon();
                if (korean !== undefined && now !== null && korean !== now)
                    await setMode(korean).catch(e => logError(e, '[unim-upgrade] 한/영 상태를 옮기지 못함'));
            }
            if (popup)
                await startService(POPUP);
        });
        if (!swapped)
            return;
        if (!this._cancelled)
            this._refocus();
        console.log(`[unim-upgrade] ${version} 로 바꿈 (데몬 ${daemon ? '교체' : '유지'})`);
    }

    /** 지금 바꾸면 치던 글이나 음성 입력을 잃는가. 취소됐을 때도 참이다. */
    async _busy() {
        return await voiceBusy() || this._cancelled ||
            global.backend.get_core_idle_monitor().get_idletime() < IDLE_MS ||
            !!this._loader._impl?._pendingReplace ||            // 앞 글자를 고치는 중
            !!this._loader._impl?._inputMethod?._preeditText;   // 조합 중에 멈춘 글자
    }

    /**
     * 창의 키보드 포커스를 잠깐 뗐다 돌려준다. 새 입력기는 그 뒤에 온 포커스만 받으므로,
     * 이것이 없으면 쓰던 칸에서 다른 창에 다녀올 때까지 한글이 들어가지 않는다.
     */
    _refocus() {
        if (!global.display.focus_window || Main.modalCount > 0)
            return;
        const actor = new St.Widget({reactive: true});
        Main.uiGroup.add_child(actor);
        try {
            const grab = Main.pushModal(actor);
            GLib.timeout_add(GLib.PRIORITY_DEFAULT, 50, () => {
                try {
                    Main.popModal(grab);
                } finally {
                    actor.destroy();
                }
                return GLib.SOURCE_REMOVE;
            });
        } catch (e) {
            actor.destroy();
            logError(e, '[unim-upgrade] 포커스를 되돌리지 못함');
        }
    }

    _ask() {
        // 옛 판의 번역 폴더는 지워졌을 수 있다.
        const {uuid, metadata} = this._loader;
        bindtextdomain(metadata['gettext-domain'] ?? uuid, `${this._path}/locale`);

        const title = _('UNIM 이 업데이트되었습니다');
        const body = _('지금 바꾸면 열려 있는 일부 앱은 다시 켤 때까지 한글이 입력되지 않습니다. 다음 로그인 때는 저절로 바뀝니다.');
        const modern = parseInt(Config.PACKAGE_VERSION, 10) >= 46;
        const source = modern
            ? new MessageTray.Source({title: 'UNIM', iconName: 'unim-korean'})
            : new MessageTray.Source('UNIM', 'unim-korean');
        source.connect('destroy', () => {
            this._source = null;
        });
        this._source = source;
        Main.messageTray.add(source);
        const notification = modern
            ? new MessageTray.Notification({source, title, body})
            : new MessageTray.Notification(source, title, body);
        notification.addAction(_('지금 바꾸기'), () => this._schedule(true));
        if (modern)
            source.addNotification(notification);
        else
            source.showNotification(notification);
    }
}
