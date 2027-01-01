// UNIM GNOME 확장 — 패키지를 올린 뒤 로그인 없이 새 판으로 바꾸기 (loader.js 가 부른다)
//
// 확장과 데몬은 D-Bus 계약을 함께 쓰므로 따로 바꾸지 않는다. 데몬이 바뀌면 GTK·Qt 입력 모듈이나
// XIM 으로 데몬에 직접 붙은 앱은 그 앱을 다시 켤 때까지 한글이 끊긴다(모듈에 재연결이 없다).
// 그런 앱이 열려 있으면 바꾸지 않고 알림으로 묻는다.
//
// 패널 메뉴의 「UNIM 다시 시작」도 여기서 한다(restartAll). 새 판이 깔려 있지 않아도 확장·데몬·팝업·
// 음성을 모두 새로 띄우며, 깔려 있으면 그 판으로 바뀐다.
import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import St from 'gi://St';
import {bindtextdomain} from 'gettext';
import {gettext as _} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Config from 'resource:///org/gnome/shell/misc/config.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as MessageTray from 'resource:///org/gnome/shell/ui/messageTray.js';
import * as ModalDialog from 'resource:///org/gnome/shell/ui/modalDialog.js';
import {MessageDialogContent} from 'resource:///org/gnome/shell/ui/dialog.js';

const DAEMON = 'org.atit.unim.InputMethod';
const POPUP = 'org.atit.unim.PopupService';
const VOICE = 'org.atit.unim.Voice';

const IDLE_MS = 1500;          // 이만큼 입력이 없을 때 바꾼다(치던 글이 끊기지 않게)
const RETRY_MS = 1000;
const STOP_TIMEOUT_MS = 5000;
const RESTART_WAIT_MS = 5000;  // 「다시 시작」은 멈춘 것을 푸는 데 쓰므로 이보다 오래 기다리지 않는다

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

/**
 * 이름을 가진 UNIM 프로세스의 PID. 없으면 0.
 * @param {string} name - 버스 이름
 * @param {boolean} any - 참이면 옛 실행 파일로 도는 것이 아니어도 돌려준다
 */
async function servicePid(name, any = false) {
    try {
        const [pid] = await bus('GetConnectionUnixProcessID', new GLib.Variant('(s)', [name]));
        // 실행 파일이 바뀌면 커널이 링크 끝에 " (deleted)" 를 붙인다.
        const exe = GLib.file_read_link(`/proc/${pid}/exe`);
        return (any ? /\/unim-[^/]*$/ : /\/unim-[^/]* \(deleted\)$/).test(exe) ? pid : 0;
    } catch {
        return 0;   // 떠 있지 않다
    }
}

/** 프로세스를 끝내고 이름이 풀릴 때까지 기다린다. 끝내기 직전에 그 프로세스가 맞는지 다시 본다. */
async function stopProcess(name, pid) {
    const same = async () => await servicePid(name, true) === pid;
    if (!pid || !await same())
        return;
    Gio.Subprocess.new(['kill', String(pid)], Gio.SubprocessFlags.NONE);
    for (let waited = 0; waited < STOP_TIMEOUT_MS; waited += 100) {
        await sleep(100);
        // 끝나자마자 누가 불러 새 프로세스가 이름을 이어받았을 수도 있다.
        if (!await same())
            return;
    }
    console.warn(`[unim-upgrade] ${name} (PID ${pid}) 이 끝나지 않아 강제로 끝냄`);
    if (await same()) {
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

/** 이 확장을 켠 적재기(loader.js). 저장소의 확장을 그대로 올린 개발용 설치에는 없다. */
function findLoader(uuid) {
    const loader = Main.extensionManager.lookup(uuid)?.stateObj;
    return loader?.installedVersion && loader.swap ? loader : null;
}

/**
 * 「다시 시작」을 쓸 수 있는가, 누르면 새 판으로 바뀌는가.
 * @param {string} uuid
 * @returns {?{newVersion: boolean}} 쓸 수 없으면 null
 */
export function restartInfo(uuid) {
    const loader = findLoader(uuid);
    if (!loader)
        return null;
    try {
        return {newVersion: loader.installedVersion() !== loader.version};
    } catch {
        return {newVersion: false};
    }
}

/**
 * 확장·데몬·팝업·음성을 모두 다시 시작한다. 한글이 끊길 앱이 열려 있으면 먼저 묻는다.
 * 설치된 판의 upgrade.js 가 하므로 새 판이 깔려 있으면 그 판으로 바뀐다.
 * @param {string} uuid
 */
export async function restartAll(uuid) {
    const loader = findLoader(uuid);
    if (!loader)
        return;
    if (hasDirectClients() && !await confirmRestart())
        return;
    const gen = loader._gen;
    const path = await loader.prepare(loader.installedVersion());
    const {Upgrade: Installed} = await import(`file://${path}/upgrade.js`);
    if (gen !== loader._gen)
        return;   // 그새 화면이 잠겼거나 확장이 꺼졌다
    loader._upgrade?.cancel();
    loader._upgrade = new Installed(loader, path);
    // 다시 시작을 모르는 옛 판으로 내려가는 중이면 판만 바꾼다.
    if (loader._upgrade.restart)
        loader._upgrade.restart();
    else
        loader._upgrade.start();
}

function confirmRestart() {
    return new Promise(resolve => {
        const dialog = new ModalDialog.ModalDialog({destroyOnClose: true});
        dialog.contentLayout.add_child(new MessageDialogContent({
            title: _('UNIM 을 다시 시작할까요?'),
            description: _('열려 있는 일부 앱은 다시 켤 때까지 한글이 입력되지 않습니다.'),
        }));
        let answer = false;
        dialog.setButtons([
            {label: _('취소'), key: Clutter.KEY_Escape, default: true, action: () => dialog.close()},
            {label: _('다시 시작'), action: () => {
                answer = true;
                dialog.close();
            }},
        ]);
        dialog.connect('destroy', () => resolve(answer));
        if (!dialog.open())
            dialog.destroy();
    });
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
        this._restartBy = 0;   // 0 이 아니면 「다시 시작」이고, 이 시각까지만 쉬는 틈을 기다린다
    }

    start() {
        this._schedule(false);
    }

    /** 바뀐 것이 없어도 모두 다시 시작한다. 물어보는 일은 부른 쪽이 끝냈다. */
    restart() {
        this._bindText();
        this._restartBy = GLib.get_monotonic_time() + RESTART_WAIT_MS * 1000;
        this._schedule(true);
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
            this._run(confirmed).catch(e => {
                logError(e, '[unim-upgrade]');
                if (this._restartBy && !this._cancelled)
                    Main.notifyError('UNIM', _('UNIM 을 다시 시작하지 못했습니다.'));
            });
            return GLib.SOURCE_REMOVE;
        });
    }

    async _run(confirmed) {
        const loader = this._loader;
        const version = loader.installedVersion();
        const restart = this._restartBy > 0;
        const [daemon, popup, voice] = await Promise.all(
            [DAEMON, POPUP, VOICE].map(name => servicePid(name, restart)));
        if (!restart && version === loader.version && !daemon && !popup && !voice)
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
            await stopProcess(VOICE, voice);
        if (popup)
            await stopProcess(POPUP, popup);
        if (await this._busy()) {
            this._schedule(confirmed);
            return;
        }

        // 새 데몬은 기본 상태로 시작하므로 한/영을 옮겨 준다. 데몬의 GetGlobalMode 는 한/영 키로
        // 바꾼 것을 모르니, 시그널로 따라가는 인디케이터의 값을 쓴다.
        const korean = loader._impl?._indicator?._isKorean;
        let alive = true;
        if (restart)
            this._commitPreedit();
        const swapped = await loader.swap(version, mod, () => this._cancelled, async () => {
            if (daemon || restart) {
                await stopProcess(DAEMON, daemon);
                await startService(DAEMON);
                const now = await waitDaemon();
                alive = now !== null;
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
        console.log(`[unim-upgrade] ${version} 로 ${restart ? '다시 시작함' : '바꿈'} (데몬 ${daemon || restart ? '교체' : '유지'})`);
        if (restart && !this._cancelled) {
            if (alive)
                Main.notify('UNIM', _('UNIM 을 다시 시작했습니다.'));
            else
                Main.notifyError('UNIM', _('UNIM 을 다시 시작하지 못했습니다.'));
        }
    }

    /** 지금 바꾸면 치던 글이나 음성 입력을 잃는가. 취소됐을 때도 참이다. */
    async _busy() {
        const voice = await voiceBusy();
        if (this._cancelled)
            return true;
        if (this._restartBy && GLib.get_monotonic_time() > this._restartBy)
            return false;
        return voice ||
            global.backend.get_core_idle_monitor().get_idletime() < IDLE_MS ||
            !!this._loader._impl?._pendingReplace ||            // 앞 글자를 고치는 중
            !!this._loader._impl?._inputMethod?._preeditText;   // 조합 중에 멈춘 글자
    }

    /** 더 기다리지 않고 다시 시작할 때, 조합 중이던 글자를 쓰던 칸에 남긴다. */
    _commitPreedit() {
        const im = this._loader._impl?._inputMethod;
        const text = im?._preeditText;
        if (!text || text === '\u200B')
            return;
        im.commitText(text);
        im._armCommitEchoGuard?.(text);   // 끝나는 데몬이 같은 글자를 또 보내도 한 번만 넣는다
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

    /** 옛 판의 번역 폴더는 지워졌을 수 있다. 새 판의 것을 읽게 한다. */
    _bindText() {
        const {uuid, metadata} = this._loader;
        bindtextdomain(metadata['gettext-domain'] ?? uuid, `${this._path}/locale`);
    }

    _ask() {
        this._bindText();
        const title = _('UNIM 이 업데이트되었습니다');
        const body = _('지금 바꾸면 열려 있는 일부 앱은 다시 켤 때까지 한글이 입력되지 않습니다. 나중에 패널 메뉴의 「UNIM 다시 시작」으로 바꿀 수 있고, 다음 로그인 때는 저절로 바뀝니다.');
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
