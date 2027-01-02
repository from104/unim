#!/bin/bash
# UNIM GNOME 확장 — 재로그인 없이 개발 사본 바꿔 끼우기 (`make dev-extension-hot`)
#
# 설치본과 같은 모양(적재기 + 판 폴더)을 홈 확장 폴더에 놓고 확장을 껐다 켠다. 처음 한 번만 재로그인.
# 원리는 crates/linux/unim-gnome-extension/loader.js 머리 주석.
set -euo pipefail

UUID=unim-gnome@from104.github.io
REPO=$(cd "$(dirname "$0")/.." && pwd)
ROOT=${UNIM_EXT_ROOT:-$HOME/.local/share/gnome-shell/extensions/$UUID}

make -s -C "$REPO" gnome-extension
# 적재기는 로그인할 때만 바뀐다 — 처음이거나 적재기 자체를 고쳤으면 이번만 재로그인이 필요하다.
relogin=1
if [ -f "$ROOT/current" ] && cmp -s "$REPO/crates/linux/unim-gnome-extension/loader.js" "$ROOT/extension.js"; then relogin=0; fi
"$REPO/tools/stage-gnome-extension.sh" "$ROOT"
VER=$(cat "$ROOT/current")
if [ "$relogin" = 1 ]; then
    echo "✅ 적재기를 깔았습니다 ($VER). 이번 한 번만 로그아웃→로그인하세요."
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
    gnome-extensions disable "$UUID" || true
    sleep 1.5
    gnome-extensions enable "$UUID" || true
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

echo "✅ $VER 설치 — 입력을 잠깐 멈추면 바뀝니다(재로그인 불필요). 확인: journalctl --user -b | grep unim-loader | tail -2"
