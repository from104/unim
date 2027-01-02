#!/bin/bash
# 꾸러미끼리 나눠 쓰는 파일(usr/lib/unim 의 공유 라이브러리·한자 사전)의 의존성을 검사한다.
#
# 실행 파일은 이 라이브러리를 실행 중에 연다(crates/core/unim-launch). ELF 의 NEEDED 에 나타나지 않아
# dpkg-shlibdeps 와 rpm 의 자동 의존성이 잡지 못하므로, 쓰는 꾸러미가 그 파일을 담은 꾸러미를
# 같은 판으로 요구하는지 여기서 본다.
#
# 사용: tools/ci/check-shared-deps.sh 꾸러미.deb|.rpm ...
set -euo pipefail

SHARED_FILES="libunim_base.so libunim_desktop.so libunim_gui.so hanja.bin"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
declare -A owner deps versions
fail=0

for f in "$@"; do
    case "$f" in
        *.deb)
            name=$(dpkg-deb -f "$f" Package)
            deps[$name]=$(dpkg-deb -f "$f" Depends | tr ',' '\n' | sed 's/^ *//')
            version=$(dpkg-deb -f "$f" Version)
            dpkg-deb -x "$f" "$tmp/$name" ;;
        *.rpm)
            name=$(rpm -qp --qf '%{NAME}' "$f")
            deps[$name]=$(rpm -qp --requires "$f")
            version=$(rpm -qp --qf '%{VERSION}-%{RELEASE}' "$f")
            mkdir -p "$tmp/$name"
            rpm2cpio "$f" | (cd "$tmp/$name" && cpio -idm --quiet) ;;
        *) echo "❌ 모르는 꾸러미: $f"; exit 1 ;;
    esac
    versions[$name]=$version
    for s in $SHARED_FILES; do
        [ -e "$tmp/$name/usr/lib/unim/$s" ] || continue
        [ -z "${owner[$s]:-}" ] || { echo "❌ $s 가 두 꾸러미에 있다: ${owner[$s]}, $name"; fail=1; }
        owner[$s]=$name
    done
done

for s in $SHARED_FILES; do
    o=${owner[$s]:-}
    [ -n "$o" ] || { echo "❌ $s 를 담은 꾸러미가 없다"; fail=1; continue; }
    version=${versions[$o]}
    users=0
    while read -r file; do
        name=${file#"$tmp"/}; name=${name%%/*}
        users=$((users + 1))
        # 여는 쪽은 RUNPATH 로 라이브러리를 찾는다. 빠지면 깔려 있어도 못 연다.
        case "$s:${file#"$tmp/$name"}" in
            lib*:/usr/bin/* | lib*:/usr/libexec/*)
                dynamic=$(readelf -d "$file")
                # shellcheck disable=SC2016  # 링커가 푸는 글자 그대로다
                if [[ "$dynamic" != *'$ORIGIN/../lib/unim'* ]]; then
                    echo "❌ RUNPATH 에 lib/unim 이 없다: ${file#"$tmp/$name"}"; fail=1
                fi ;;
        esac
        # deb 는 `이름 (= 판)`, rpm 은 `이름 = 판` 또는 `이름(아키텍처) = 판`
        if [ "$name" = "$o" ] \
            || grep -qxF "$o (= $version)" <<<"${deps[$name]}" \
            || sed 's/([^)]*)//' <<<"${deps[$name]}" | grep -qxF "$o = $version"; then
            continue
        fi
        echo "❌ $name 이 $s 를 쓰면서 $o 를 같은 판($version)으로 요구하지 않는다: ${file#"$tmp/$name"}"
        fail=1
    done < <(grep -rlaF "$s" "$tmp"/*/usr/bin "$tmp"/*/usr/libexec "$tmp"/*/usr/lib "$tmp"/*/usr/lib64 2>/dev/null || true)
    if [ "$users" -eq 0 ]; then echo "❌ $s 를 쓰는 파일이 없다"; fail=1; fi
    echo "  $s: $o 에 있음, 쓰는 파일 $users 개"
done
[ "$fail" -eq 0 ] && echo "  ok  나눠 쓰는 파일의 꾸러미 의존성"
exit "$fail"
