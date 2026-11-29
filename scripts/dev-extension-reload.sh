#!/bin/bash
# UNIM GNOME 확장 — 재로그인 없이 개발 사본 바꿔 끼우기 (`make dev-extension-hot`)
#
# 처음 한 번: 홈 확장 폴더에 적재기(scripts/dev-extension-loader.js)를 깐다 → 그때만 재로그인.
# 그 뒤로는: 새 하위 폴더 r<N> 에 확장 코드를 복사 → current 갱신 → 확장 끄고 켜기.
# 원리와 한계는 dev-extension-loader.js 머리 주석. 개발 사본 전용 — deb 설치본과 무관하다.
set -euo pipefail

UUID=unim-gnome@from104.github.io
REPO=$(cd "$(dirname "$0")/.." && pwd)
SRC=$REPO/unim-gnome-extension
ROOT=${UNIM_EXT_ROOT:-$HOME/.local/share/gnome-shell/extensions/$UUID}
KEEP=3   # 남겨 둘 r<N> 폴더 수 (현재 판 포함)

# 확장 파일 한 벌을 대상 폴더에 복사 (make dev-extension 과 같은 목록)
copy_set() {
    local dst=$1
    mkdir -p "$dst/schemas" "$dst/icons"
    cp -f "$SRC"/*.js "$SRC"/*.css "$SRC"/metadata.json "$dst/"
    cp -f "$SRC"/schemas/*.xml "$dst/schemas/" 2>/dev/null || true
    cp -f "$REPO"/data/icons/unim-{korean,english,disabled}.svg "$dst/icons/" 2>/dev/null || true
    glib-compile-schemas "$dst/schemas" 2>/dev/null || true
}

# 루트에는 셸이 직접 읽는 것(metadata·스키마·스타일시트·아이콘)과 적재기만 둔다
copy_set "$ROOT"
cp -f "$REPO/scripts/dev-extension-loader.js" "$ROOT/extension.js"

last=$(find "$ROOT" -maxdepth 1 -type d -name 'r[0-9]*' -printf '%f\n' | sed 's/^r//' | sort -n | tail -1)
n=$(( ${last:-0} + 1 ))
copy_set "$ROOT/r$n"
echo "r$n" > "$ROOT/current"

if [ ! -f "$ROOT/.dev-loader" ]; then
    touch "$ROOT/.dev-loader"
    echo "✅ 적재기를 처음 깔았습니다 (r$n). 이번 한 번만 로그아웃→로그인하세요."
    echo "   다음부터는 make dev-extension-hot 만으로 바뀐 코드가 올라갑니다."
    exit 0
fi

# 끄고 바로 켜면 실세션 셸이 켜기를 놓쳐 INACTIVE(2)로 남는 일이 있었다(2026-11-30) —
# 꺼진 뒤 잠깐 기다렸다 켜고, ACTIVE(1)가 될 때까지 확인해 안 되면 한 번 더 시도한다.
ext_state() {
    gdbus call --session --dest org.gnome.Shell.Extensions --object-path /org/gnome/Shell/Extensions \
        --method org.gnome.Shell.Extensions.GetExtensionInfo "$UUID" 2>/dev/null \
        | grep -oE "'state': <[0-9.]+>" | grep -oE '[0-9]+' | head -1
}
for attempt in 1 2 3; do
    gnome-extensions disable "$UUID"
    sleep 1.5
    gnome-extensions enable "$UUID"
    for _ in 1 2 3 4 5 6; do
        sleep 0.5
        [ "$(ext_state)" = 1 ] && break 2
    done
    echo "⚠️  확장이 켜지지 않았습니다(state=$(ext_state)) — 다시 시도 ($attempt/3)"
done
if [ "$(ext_state)" != 1 ]; then
    echo "❌ 확장을 켜지 못했습니다. 직접 켜 주세요: gnome-extensions enable $UUID" >&2
    exit 1
fi

# 오래된 판 정리 (현재 판은 지우지 않는다 — 실행 중 코드가 지연 import 할 수 있음)
find "$ROOT" -maxdepth 1 -type d -name 'r[0-9]*' -printf '%f\n' | sed 's/^r//' | sort -n \
    | head -n -"$KEEP" | while read -r old; do rm -rf "${ROOT:?}/r$old"; done

echo "✅ r$n 적재 (재로그인 불필요). 확인: journalctl --user -b | grep unim-dev-loader | tail -2"
