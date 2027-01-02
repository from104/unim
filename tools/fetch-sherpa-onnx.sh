#!/usr/bin/env bash
# sherpa-onnx 미리 빌드된 정적 라이브러리를 받아 sha256 을 대조하고, 풀린 lib 폴더 경로를 출력한다.
#
# sherpa-onnx-sys 의 build.rs 는 SHERPA_ONNX_LIB_DIR 이 없으면 같은 파일을 체크섬 없이 받는다.
# 배포 빌드는 이 스크립트로 받은 폴더를 SHERPA_ONNX_LIB_DIR 로 넘겨 그 경로를 막는다.
#
# 사용: tools/fetch-sherpa-onnx.sh [linux-x64|win-x64]   (생략하면 지금 기계)
#   캐시 폴더: $SHERPA_ONNX_CACHE (기본 target/sherpa-onnx)
#   크레이트 버전(crates/voice/unim-voice-engines/sherpa-onnx/Cargo.toml 의 sherpa-onnx =2.0.4)을 올리면 아래 VERSION·SHA 도 함께 바꾼다.
set -euo pipefail

VERSION=2.0.4
platform=${1:-}
if [ -z "$platform" ]; then
    case "$(uname -s)-$(uname -m)" in
        Linux-x86_64) platform=linux-x64 ;;
        MINGW*-x86_64 | MSYS*-x86_64 | CYGWIN*-x86_64) platform=win-x64 ;;
        *) echo "fetch-sherpa-onnx: 지원하지 않는 기계: $(uname -s)-$(uname -m)" >&2; exit 2 ;;
    esac
fi

case "$platform" in
    linux-x64)
        name="sherpa-onnx-v${VERSION}-linux-x64-static-lib"
        sha=26b2dcc7d07885bf3d0662c656bd6f8bdd24f83dad024fead68b1571aba052ed ;;
    win-x64)
        # Rust MSVC 기본 CRT(/MD)와 맞춘다. 크레이트가 받는 MT 판은 /MD 와 섞으면 링크가 깨진다.
        name="sherpa-onnx-v${VERSION}-win-x64-static-MD-Release-lib"
        sha=c9afb449c896c823fe29fb46d1a7e05fb064258547b3496ad227fad9f8ddaf07 ;;
    *) echo "fetch-sherpa-onnx: 알 수 없는 플랫폼: $platform" >&2; exit 2 ;;
esac

cache=${SHERPA_ONNX_CACHE:-target/sherpa-onnx}
mkdir -p "$cache"
cache=$(cd "$cache" && pwd)
archive="$cache/$name.tar.bz2"
dir="$cache/$name"

if [ ! -f "$dir/.verified" ]; then
    if [ ! -f "$archive" ] || ! echo "$sha  $archive" | sha256sum -c --status; then
        url="https://github.com/k2-fsa/sherpa-onnx/releases/download/v${VERSION}/$name.tar.bz2"
        echo "fetch-sherpa-onnx: $url" >&2
        curl -fL --retry 4 --retry-delay 5 -o "$archive.part" "$url"
        mv "$archive.part" "$archive"
    fi
    if ! echo "$sha  $archive" | sha256sum -c --status; then
        echo "fetch-sherpa-onnx: sha256 불일치: $archive" >&2
        rm -f "$archive"
        exit 1
    fi
    rm -rf "$dir"
    tar -xjf "$archive" -C "$cache"
    if [ ! -d "$dir/lib" ]; then
        echo "fetch-sherpa-onnx: 압축에 lib 폴더가 없다: $dir" >&2
        exit 1
    fi
    touch "$dir/.verified"
fi

echo "$dir/lib"
