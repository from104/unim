// UNIM GNOME 확장 — 적재기. 설치본에서는 이 파일이 `extension.js` 자리에 놓인다
// (scripts/stage-gnome-extension.sh). 진짜 확장은 `current` 파일이 가리키는 판 폴더에 있다.
//
// GNOME Shell 은 같은 주소의 모듈을 한 번만 읽으므로(ESM 캐시), 패키지를 올려도 다시 로그인할
// 때까지 옛 코드가 돈다. 판마다 폴더 이름이 다르면 주소도 달라 새 코드를 읽을 수 있다.
//
// 이 파일만은 로그인해야 바뀐다. 그러니 "새 판의 코드를 읽고 갈아 끼우는 것" 외의 판단은
// 넣지 말 것 — 언제 어떻게 바꿀지는 **새 판의** upgrade.js 가 정한다.
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import St from 'gi://St';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

/** 패키지 설치가 다 끝나면 deb postinst·rpm posttrans 가 건드리는 파일. */
const STAMP = GLib.getenv('UNIM_EXT_RELOAD_STAMP') || '/run/unim-gnome-reload';

const read = path => new TextDecoder().decode(GLib.file_get_contents(path)[1]);

export default class UnimLoader extends Extension {
    async enable() {
        const gen = this._gen = (this._gen ?? 0) + 1;
        // 셸이 읽은 루트의 스타일시트는 판마다 바꿀 수 없다. 걷어 내고 판 폴더의 것을 쓴다.
        this._theme().unload_stylesheet(this.dir.get_child('stylesheet.css'));
        try {
            this._monitor = Gio.File.new_for_path(STAMP).monitor_file(Gio.FileMonitorFlags.NONE, null);
            this._monitor.connect('changed', () => this._checkUpgrade());
        } catch (e) {
            logError(e, '[unim-loader] 업그레이드를 감시하지 못함');   // 다음 로그인 때 바뀐다
        }

        // 데몬을 바꾸는 중에 잠겼다 풀렸으면 새 데몬이 뜰 때까지 기다린다.
        while (this._swapping)
            await this._swapping;
        if (gen !== this._gen)
            return;

        // 잠금 해제 등으로 다시 켜질 때는 돌던 판을 그대로 켠다(교체는 upgrade.js 가 정한다).
        if (!this._mod) {
            try {
                const next = this.installedVersion();
                const mod = await this.load(next);
                if (gen !== this._gen)
                    return;   // 읽는 사이에 꺼졌다
                this._mod = mod;
                this.version = next;
            } catch (e) {
                logError(e, '[unim-loader] 확장을 읽지 못함');
                return;
            }
        }
        this._start();
        this._checkUpgrade();
    }

    disable() {
        this._gen = (this._gen ?? 0) + 1;
        this._monitor?.cancel();
        this._monitor = null;
        this._upgrade?.cancel();
        this._upgrade = null;
        this._stop();
    }

    /** 디스크에 설치된 판 이름. */
    installedVersion() {
        return read(`${this.path}/current`).trim();
    }

    /** 판 폴더의 확장 모듈을 읽는다(켜지는 않는다). */
    async load(version) {
        return import(`file://${await this.prepare(version)}/extension.js`);
    }

    /**
     * 판 폴더를 세션 폴더(로그아웃하면 사라진다)에 복사하고 그 경로를 돌려준다. 패키지를 올리면
     * 설치 폴더의 옛 판은 지워지는데, 바꾸기 전까지 도는 옛 판도 아이콘·스키마를 읽어야 한다.
     * 셸의 번역 함수가 경로에서 확장을 찾으므로 `gnome-shell/extensions/<UUID>/` 모양을 지킨다.
     */
    async prepare(version) {
        if (!version)
            throw new Error('판 이름이 비었다');
        const dst = this._versionPath(version);
        if (GLib.file_test(dst, GLib.FileTest.IS_DIR))
            return dst;
        GLib.mkdir_with_parents(GLib.path_get_dirname(dst), 0o700);
        const tmp = `${dst}.${GLib.uuid_string_random()}`;
        await new Promise((resolve, reject) => {
            const cp = Gio.Subprocess.new(['cp', '-r', `${this.path}/${version}`, tmp], Gio.SubprocessFlags.NONE);
            cp.wait_check_async(null, (proc, res) => {
                try {
                    resolve(proc.wait_check_finish(res));
                } catch (e) {
                    reject(e);
                }
            });
        });
        // 동시에 두 번 불려도 먼저 옮긴 쪽을 쓴다.
        if (GLib.file_test(dst, GLib.FileTest.IS_DIR))
            Gio.Subprocess.new(['rm', '-rf', tmp], Gio.SubprocessFlags.NONE);
        else
            Gio.File.new_for_path(tmp).move(Gio.File.new_for_path(dst), Gio.FileCopyFlags.NONE, null, null);
        return dst;
    }

    /**
     * 돌던 판을 끄고 `mod` 를 켠다. `between` 은 둘 다 꺼진 동안 돈다(데몬 교체 자리).
     * 사이에 확장이 꺼지면 새 판은 켜지 않고 기억만 한다. 기다리는 동안 `cancelled()` 가 참이 되면
     * 아무것도 하지 않고 false 를 돌려준다.
     */
    async swap(version, mod, cancelled, between) {
        // 설치 신호가 겹쳐 와도 교체는 하나씩 한다.
        while (this._swapping)
            await this._swapping;
        if (cancelled())
            return false;
        let done;
        this._swapping = new Promise(resolve => (done = resolve));
        const gen = this._gen;
        const old = this.version;
        this._stop();
        this._mod = mod;
        this.version = version;
        try {
            await between?.();
        } finally {
            this._swapping = null;
            done();
            if (gen === this._gen)
                this._start();
        }
        if (old !== version)
            Gio.Subprocess.new(['rm', '-rf', this._versionPath(old)], Gio.SubprocessFlags.NONE);
        return true;
    }

    _versionPath(version) {
        return `${GLib.get_user_runtime_dir()}/unim/gnome-shell/extensions/${this.uuid}/${version}`;
    }

    /** 지금 테마. 사용자가 테마를 바꾸면 객체가 바뀌므로 그때그때 얻는다. */
    _theme() {
        return St.ThemeContext.get_for_stage(global.stage).get_theme();
    }

    _start() {
        if (this._impl)
            return;
        const path = this._versionPath(this.version);
        const dir = Gio.File.new_for_path(path);
        try {
            const metadata = JSON.parse(read(`${path}/metadata.json`));
            // `gnome-extensions info` 가 보여 주는 값도 도는 판에 맞춘다.
            Object.assign(Main.extensionManager.lookup(this.uuid)?.metadata ?? {}, metadata);
            this._impl = new this._mod.default({...metadata, dir, path});
            this._stylesheet = dir.get_child('stylesheet.css');
            this._theme().load_stylesheet(this._stylesheet);
            this._impl.enable();
            console.log(`[unim-loader] ${this.version} 켬`);
        } catch (e) {
            logError(e, `[unim-loader] ${this.version} 을 켜지 못함`);
        }
    }

    _stop() {
        try {
            this._impl?.disable();
        } catch (e) {
            logError(e, '[unim-loader] 끄는 중 오류');
        }
        this._impl = null;
        if (this._stylesheet)
            this._theme().unload_stylesheet(this._stylesheet);
        this._stylesheet = null;
    }

    async _checkUpgrade() {
        const gen = this._gen;
        try {
            const path = await this.prepare(this.installedVersion());
            const {Upgrade} = await import(`file://${path}/upgrade.js`);
            if (gen !== this._gen)
                return;
            this._upgrade?.cancel();
            this._upgrade = new Upgrade(this, path);
            this._upgrade.start();
        } catch (e) {
            logError(e, '[unim-loader] 새 판을 확인하지 못함');   // 돌던 판이 계속 돈다
        }
    }
}
