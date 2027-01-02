#!/usr/bin/env bash
# 디버그 기호 꾸러미(dbgsym·debuginfo)를 풀어 배포판별 묶음 하나로 만든다.
# 사용법: tools/ci/pack-symbols.sh <tag> <기호 꾸러미 폴더> <사용자 꾸러미 폴더>
#         (build-deb.sh·build-rpm.sh 가 부른다)
# 결과: symbols/unim-symbols-<tag>.tar.xz — 안에 <tag>/usr/lib/debug/…
# 쓰는 법은 docs/dev/release/debug-symbols.md.

set -euo pipefail

TAG="${1:?사용법: pack-symbols.sh <tag> <기호 꾸러미 폴더> <사용자 꾸러미 폴더>}"
SYM="$(cd "${2:?기호 꾸러미 폴더가 없다}" && pwd)"
USER_PKGS="$(cd "${3:?사용자 꾸러미 폴더가 없다}" && pwd)"
OUT="$PWD/symbols"
TREE="$(mktemp -d)"
trap 'rm -rf "$TREE"' EXIT
mkdir -p "$TREE/$TAG" "$TREE/user" "$OUT"

unpack() {  # <꾸러미 폴더> <풀 곳>
    local p
    for p in "$1"/*; do
        case "$p" in
            *.deb|*.ddeb) dpkg-deb -x "$p" "$2" ;;
            *.rpm) (cd "$2" && rpm2cpio "$p" | cpio -idmu --quiet) ;;
        esac
    done
}
unpack "$SYM" "$TREE/$TAG"
unpack "$USER_PKGS" "$TREE/user"

# 사용자가 받는 실행 파일마다 build-id 가 같은 기호 파일이 있어야 죽은 자리를 찾을 수 있다.
total=0 missing=0
while IFS= read -r -d '' f; do
    [ "$(head -c4 "$f" | od -An -tx1 | tr -d ' ')" = 7f454c46 ] || continue
    total=$((total + 1))
    id=$(readelf -n "$f" 2>/dev/null | awk '/Build ID: / && !n++ {print $NF}')
    dbg="$TREE/$TAG/usr/lib/debug/.build-id/${id:0:2}/${id:2}.debug"
    # 음성 엔진의 C++ 라이브러리는 줄 번호 없이 빌드하므로 함수 이름(.symtab)만 본다.
    want=.debug_line
    case "$f" in */lib/unim-voice/*) want=.symtab ;; esac
    if [ -z "$id" ] || ! readelf -SW "$dbg" 2>/dev/null | grep -F " $want " >/dev/null; then
        echo "❌ 기호($want)가 없다: ${f#"$TREE/user"} (build-id ${id:-없음})"
        missing=$((missing + 1))
    fi
done < <(find "$TREE/user" -type f -print0)
# 섹션이 있어도 gdb 가 읽지 못하는 기호가 있다. 같은 라이브러리(BFD)로 끝까지 읽어 본다.
while IFS= read -r -d '' dbg; do
    if ! objcopy --decompress-debug-sections "$dbg" "$TREE/readable"; then
        echo "❌ 기호를 읽지 못한다: ${dbg#"$TREE/"}"
        missing=$((missing + 1))
    fi
    rm -f "$TREE/readable"
done < <(find "$TREE/$TAG/usr/lib/debug" -type f -print0)
if [ "$total" -eq 0 ] || [ "$missing" -ne 0 ]; then
    echo "❌ $TAG 기호 묶음: 실행 파일 $total개 가운데 기호가 없거나 읽히지 않는 것이 $missing개다"
    exit 1
fi

# debuginfo 에는 소스(usr/src/debug)도 들어 있다. 저장소에 있으므로 뺀다.
tar -C "$TREE" -cf - "$TAG/usr/lib/debug" | xz -T0 > "$OUT/unim-symbols-$TAG.tar.xz"
echo "  ok  기호 묶음: 실행 파일 $total개, $(stat -c%s "$OUT/unim-symbols-$TAG.tar.xz") bytes"
