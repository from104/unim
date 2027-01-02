#!/bin/bash
# GNOME 확장을 설치 모양으로 놓는다: tools/stage-gnome-extension.sh <대상 폴더>
#
#   <대상>/extension.js        ← loader.js (적재기, 로그인할 때만 바뀐다)
#   <대상>/current             ← 지금 판 폴더 이름
#   <대상>/<버전>-<내용 해시>/  ← 확장 본체 한 벌
#   <대상>/{prefs,logging}.js, metadata.json, schemas/, locale/  ← 셸과 설정 창이 직접 읽는 것
#   <대상>/stylesheet.css, icons/  ← 0.5.1 이하에서 올린 직후, 다시 로그인할 때까지 도는 옛 확장이 읽는 것
#
# 내용이 바뀌면 폴더 이름이 바뀌어야 도는 셸이 새 코드를 읽는다(loader.js 머리말).
# 미리 `make gnome-extension` 으로 icons·schemas·locale 을 만들어 둘 것.
set -euo pipefail

SRC=$(cd "$(dirname "$0")/.." && pwd)/crates/linux/unim-gnome-extension
DST=${1:?대상 폴더를 적으세요}
VERSION=$(sed -n 's/.*"version": "\([^"]*\)".*/\1/p' "$SRC/metadata.json")

mkdir -p "$DST"
[[ $VERSION =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "metadata.json 의 버전을 읽지 못함: '$VERSION'" >&2; exit 1; }

NEW=$(mktemp -d "$DST/.stage-XXXXXX")
trap 'rm -rf "$NEW"' EXIT
for f in "$SRC"/*.js; do
    case ${f##*/} in loader.js|prefs.js) ;; *) cp "$f" "$NEW/" ;; esac
done
cp "$SRC/stylesheet.css" "$SRC/metadata.json" "$NEW/"
for d in icons schemas locale; do
    [ ! -d "$SRC/$d" ] || cp -r "$SRC/$d" "$NEW/"
done
glib-compile-schemas "$NEW/schemas"
find "$NEW" -type d -exec chmod 755 {} +
find "$NEW" -type f -exec chmod 644 {} +

HASH=$(cd "$NEW" && find . -type f | LC_ALL=C sort | xargs -d '\n' sha256sum | sha256sum | cut -c1-8)
NAME=$VERSION-$HASH

rm -rf "${DST:?}/$NAME"
mv "$NEW" "$DST/$NAME"

install -m 644 "$SRC/loader.js" "$DST/extension.js"
install -m 644 "$SRC/prefs.js" "$SRC/logging.js" "$SRC/metadata.json" "$SRC/stylesheet.css" "$DST/"
# 도는 셸이 .mo·gschemas.compiled 를 mmap 하고 있다. 제자리에 덮어쓰면 셸이 죽으므로 새 파일로 바꾼다.
for d in icons schemas locale; do
    [ ! -d "$DST/$NAME/$d" ] || cp -r --remove-destination "$DST/$NAME/$d" "$DST/"
done
# 읽는 쪽이 빈 파일을 보지 않게 이름 바꾸기로 놓는다.
echo "$NAME" > "$DST/.current.tmp"
chmod 644 "$DST/.current.tmp"
mv "$DST/.current.tmp" "$DST/current"

# 옛 판과, 판 폴더가 없던 0.5.1 까지의 설치가 남긴 코드를 걷는다. 도는 코드는 메모리에 있다.
find "$DST" -mindepth 1 -maxdepth 1 -type d -name '[0-9]*.[0-9]*.[0-9]*-????????' ! -name "$NAME" -exec rm -rf {} +
find "$DST" -mindepth 1 -maxdepth 1 -type f -name '*.js' ! -name extension.js ! -name prefs.js ! -name logging.js -delete
