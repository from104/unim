#!/usr/bin/env bash
# GitHub 우분투 러너에서 apt-get 을 부르는 얇은 껍데기 — 느린 미러에서 빠져나온다.
#
# 러너는 azure.archive.ubuntu.com 을 먼저 쓴다. 이 미러가 가끔 수백 kB/s 로 느려지는데,
# 끊기지는 않아서 apt 가 다음 미러로 넘어가지 않는다(2026-12-22 실측: 평소 35~55초 걸리던
# 설치가 5분·15분, 한 번은 잡 제한 시간을 넘겨 취소). 그래서 내려받기에만 시간 제한을 두고,
# 넘기면 archive.ubuntu.com 으로 바꿔 이어서 받는다. 이미 받은 .deb 는 apt 가 다시 쓴다.
#
# 사용법: tools/ci/apt-runner.sh <apt-get 인자...>
#   예: tools/ci/apt-runner.sh build-dep ./packaging
#       tools/ci/apt-runner.sh install --no-install-recommends gjs
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive
LIMIT="${UNIM_APT_DOWNLOAD_LIMIT:-90}"   # 초

fetch() {
    sudo timeout -k 10 "$1" apt-get update -qq \
        && sudo timeout -k 10 "$1" apt-get -y -qq --download-only "${@:2}"
}

if ! fetch "$LIMIT" "$@"; then
    echo "::warning::apt 내려받기가 ${LIMIT}초를 넘겼거나 실패해 archive.ubuntu.com 으로 바꿉니다."
    for f in /etc/apt/apt-mirrors.txt /etc/apt/sources.list /etc/apt/sources.list.d/*; do
        [ -f "$f" ] || continue
        sudo sed -i 's#azure\.archive\.ubuntu\.com#archive.ubuntu.com#g' "$f"
    done
    fetch 300 "$@"
fi
sudo -E apt-get -y -qq "$@"
