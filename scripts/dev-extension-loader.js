// UNIM GNOME 확장 — 개발용 적재기 (scripts/dev-extension-reload.sh 가 확장 폴더의 extension.js 로 깐다)
//
// GNOME Shell 은 확장의 extension.js 를 파일 URL 로 **한 번만** import 하고(ESM 캐시), Wayland 에서는
// 셸 재시작 = 세션 종료라 확장 코드를 바꾸려면 재로그인해야 한다. 이 적재기는 진짜 코드를
// `current` 파일이 가리키는 하위 폴더(r1, r2, …)에서 읽는다 — 새 폴더 = 새 URL = 새 코드이므로
// "새 폴더에 복사 → current 갱신 → 확장 끄고 켜기"만으로 재로그인 없이 바뀐 코드가 올라온다.
// GType 이름은 셸이 gtypeNameBasedOnJSPath 로 폴더 이름을 붙여 주므로 판끼리 겹치지 않는다.
// 이전 판의 모듈은 메모리에 남는다(GJS 는 모듈을 내리지 못함) — 개발 사본 전용, deb 에 넣지 말 것.
import GLib from 'gi://GLib';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

export default class UnimDevLoader extends Extension {
    enable() {
        const gen = this._gen = (this._gen ?? 0) + 1;
        let sub;
        try {
            const [, bytes] = GLib.file_get_contents(`${this.path}/current`);
            sub = new TextDecoder().decode(bytes).trim();
        } catch (e) {
            logError(e, '[unim-dev-loader] current 파일을 못 읽음');
            return;
        }
        console.log(`[unim-dev-loader] ${sub} 적재`);
        import(`file://${this.path}/${sub}/extension.js`).then(m => {
            if (gen !== this._gen)
                return; // 적재 중에 꺼졌다
            // metadata(dir·path)는 확장 루트 그대로 — 설정 스키마·번역·lookupByURL 이 루트 기준으로 동작한다.
            this._impl = new m.default(this.metadata);
            this._impl.enable();
        }).catch(e => logError(e, `[unim-dev-loader] ${sub} 적재 실패`));
    }

    disable() {
        this._gen = (this._gen ?? 0) + 1;
        try {
            this._impl?.disable();
        } catch (e) {
            logError(e, '[unim-dev-loader] disable 실패');
        }
        this._impl = null;
    }
}
