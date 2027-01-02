#!/usr/bin/env bash
# 로컬 배포판 매트릭스 빌드 — CI 와 같은 tools/ci/* 를 컨테이너에서 돌린다.
#
# 개발자가 릴리스 전에 6개 배포판 빌드를 손안에서 재현하는 도구다. 워크플로
# YAML 은 얇은 호출자일 뿐 실제 로직은 tools/ci/ 에 있으므로, 여기서 통과한
# 것은 CI 에서도 통과한다 (러너 사양 차이는 예외).
#
# 사용법: tools/build-linux-matrix.sh [--only <tag>[,<tag>…]] [--smoke] [--fresh]
#   --only  : 일부 레그만 (예: --only el10,debian13)
#   --smoke : 각 컨테이너에서 실설치 검증까지 (기본은 빌드+게이트만)
#   --fresh : 보관해 둔 도구 이미지와 컴파일 결과를 쓰지 않고 처음부터
#
# 소스는 git ls-files 기준으로 컨테이너 안 /build 에 복사된다 — 호스트
# 작업 트리는 건드리지 않고(target/·debs/ 오염 없음), 미커밋 변경도 포함된다.
# 산출물은 dist/linux/<tag>/ 로 나온다.
#
# 다시 쓰는 것:
#   - 받은 크레이트 소스: 볼륨 unim-cargo-registry·unim-cargo-git (배포판끼리 공유)
#   - 빌드 도구를 깔아 둔 이미지: unim-build:<tag>-<지문>. 지문은 bootstrap 스크립트,
#     의존성 선언, 주 번호라서 그중 하나가 바뀌면(적어도 매주) 새로 만든다.
#   - 컴파일 결과: 볼륨 unim-target-<tag>. 배포판마다 링크 대상이 달라 나누어 둔다.
#     바뀐 파일을 가려내는 규칙은 tools/ci/build-cache.py 에 있다.
# 모두 지우기: podman volume rm unim-target-<tag>, podman rmi unim-build:<…>

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

# tag → 이미지·채널. 새 배포판 지원은 이 표와 워크플로 매트릭스에 함께 추가.
declare -A IMAGE=(
    [ubuntu24.04]=ubuntu:24.04
    [ubuntu26.04]=ubuntu:26.04
    [debian13]=debian:13
    [fedora43]=fedora:43
    [fedora44]=fedora:44
    [el10]=almalinux:10
)
declare -A KIND=(
    [ubuntu24.04]=deb [ubuntu26.04]=deb [debian13]=deb
    [fedora43]=rpm [fedora44]=rpm [el10]=rpm
)
ORDER=(ubuntu24.04 ubuntu26.04 debian13 fedora43 fedora44 el10)

ONLY="" SMOKE="" FRESH=""
while [ $# -gt 0 ]; do
    case "$1" in
        --only)  ONLY="$2"; shift 2 ;;
        --smoke) SMOKE="--smoke"; shift ;;
        --fresh) FRESH=1; shift ;;
        *) echo "알 수 없는 인자: $1"; exit 1 ;;
    esac
done

RUNTIME=""
for c in podman docker; do
    command -v "$c" >/dev/null && { RUNTIME="$c"; break; }
done
[ -n "$RUNTIME" ] || { echo "❌ podman/docker 가 없다"; exit 1; }

# 소스 스냅샷: 추적 파일 + 미추적-비무시 파일 (미커밋 변경 포함, target/ 등 제외).
# build-rpm.sh 의 git archive 가 HEAD 를 요구하므로 .git 도 같이 담는다.
SNAP="$(mktemp -d)"
trap 'rm -rf "$SNAP"' EXIT
git ls-files -co --exclude-standard -z | tar --null -T - -cf "$SNAP/src.tar"
if [ -d .git ]; then
    tar -rf "$SNAP/src.tar" .git
else
    # 딸린 작업 폴더(git worktree)의 .git 은 본 저장소를 가리키는 파일이라 컨테이너에서 쓸 수 없다.
    git clone -q --bare --depth 1 "file://$ROOT" "$SNAP/git/.git"
    git -C "$SNAP/git/.git" config core.bare false
    tar -rf "$SNAP/src.tar" -C "$SNAP/git" .git
fi

# 빌드 도구를 깔아 둔 이미지 이름을 찍는다. 없으면 만든다(진행 상황은 stderr).
prepared_image() {
    local tag="$1" kind="$2" img="$3" key name cid old
    if [ "$kind" = rpm ]; then key=packaging/rpm/unim.spec; else key=packaging/debian/control; fi
    key=$( { cat "tools/ci/bootstrap-$kind.sh" "$key"; date +%G-%V; } | sha256sum | cut -c1-12)
    name="unim-build:$tag-$key"
    if [ -z "$FRESH" ] && "$RUNTIME" image inspect "$name" >/dev/null 2>&1; then
        echo "빌드 도구 이미지 다시 씀: $name" >&2
        echo "$name"; return
    fi
    echo "빌드 도구 이미지 만드는 중: $name" >&2
    "$RUNTIME" pull -q "$img" >&2 || return 1
    cid=$("$RUNTIME" create -v "$SNAP/src.tar:/src.tar:ro" -w / "$img" bash -c "
        set -euo pipefail
        mkdir -p /build && tar -xf /src.tar -C /build && cd /build
        tools/ci/bootstrap-$kind.sh $tag
        cd / && rm -rf /build") || return 1
    if ! "$RUNTIME" start -a "$cid" >&2 || ! "$RUNTIME" commit "$cid" "$name" >/dev/null; then
        "$RUNTIME" rm -f "$cid" >/dev/null; return 1
    fi
    "$RUNTIME" rm -f "$cid" >/dev/null
    # 이 배포판의 지난 이미지는 더 쓰지 않는다.
    for old in $("$RUNTIME" images --format '{{.Repository}}:{{.Tag}}' | sed 's#^localhost/##' | grep "^unim-build:$tag-" || true); do
        [ "$old" = "$name" ] || "$RUNTIME" rmi "$old" >/dev/null 2>&1 || true
    done
    echo "$name"
}

CACHE_ENV=()
[ -n "$FRESH" ] || CACHE_ENV=(-e UNIM_BUILD_CACHE=/cache)

pass=() fail=()
for tag in "${ORDER[@]}"; do
    if [ -n "$ONLY" ] && [[ ",$ONLY," != *",$tag,"* ]]; then continue; fi
    kind="${KIND[$tag]}"
    img="${IMAGE[$tag]}"
    out="$ROOT/dist/linux/$tag"
    mkdir -p "$out"
    echo ""
    echo "━━━ $tag ($img, $kind) ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
    if ready=$(prepared_image "$tag" "$kind" "$img") && "$RUNTIME" run --rm \
        -v "$SNAP/src.tar:/src.tar:ro" \
        -v "$out:/out" \
        -v unim-cargo-registry:/root/.cargo/registry \
        -v unim-cargo-git:/root/.cargo/git \
        -v "unim-target-$tag:/cache" ${CACHE_ENV[@]+"${CACHE_ENV[@]}"} \
        -w /build "$ready" bash -c "
            set -euo pipefail
            tar -xf /src.tar -C /build
            # 같은 배포판을 두 번 동시에 빌드하면 컴파일 결과가 섞인다.
            exec 9>/cache/lock; flock -n 9 || { echo '같은 배포판 빌드가 돌고 있어 끝나기를 기다린다'; flock 9; }
            # 이미지의 꾸러미 목록은 며칠 지났을 수 있다. 실설치 전에 새로 받는다.
            if [ -n '$SMOKE' ] && [ '$kind' = deb ]; then apt-get update -qq; fi
            tools/ci/build-${kind}.sh $tag $SMOKE
            cp -f ${kind}s/*.${kind} ${kind}s/SHA256SUMS-$tag /out/
            # 기호 묶음은 배포본(--fresh)에서만 나온다.
            rm -f /out/unim-symbols-*
            cp -f symbols/*.tar.xz /out/ 2>/dev/null || true
        "; then
        pass+=("$tag")
    else
        fail+=("$tag")
    fi
done

echo ""
echo "━━━ 결과 ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
[ "${#pass[@]}" -gt 0 ] && echo "✅ 통과: ${pass[*]}"
[ "${#fail[@]}" -gt 0 ] && { echo "❌ 실패: ${fail[*]}"; exit 1; }
echo "산출물: dist/linux/<tag>/"
