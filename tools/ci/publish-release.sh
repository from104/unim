#!/usr/bin/env bash
# 초안 릴리스에 파일을 모두 올리고, 올라간 이름과 크기를 대조한 뒤 공개한다(.github/workflows/release.yml).
# 사용법: tools/ci/publish-release.sh <태그> <파일 폴더> <본문 파일>
# 공개한 릴리스는 잠겨서 고칠 수 없다. 이미 공개된 태그면 멈추고, 지난 실행이 남긴 초안이면 지우고 다시 만든다.

set -euo pipefail

TAG="${1:?태그}"; DIR="${2:?파일 폴더}"; BODY="${3:?본문 파일}"

if draft=$(gh release view "$TAG" --json isDraft --jq .isDraft 2>/dev/null); then
    [ "$draft" = true ] || { echo "::error::$TAG 은 이미 공개됐다. 고치려면 버전을 올린다."; exit 1; }
    gh release delete "$TAG" --yes   # 태그는 남는다
fi
gh release create "$TAG" --draft --verify-tag --title "UNIM ${TAG#v}" --notes-file "$BODY" "$DIR"/*

"$(dirname "${BASH_SOURCE[0]}")/verify-release-assets.sh" "$TAG" "$DIR"/SHA256SUMS*
if ! diff <(find "$DIR" -type f -printf '%f %s\n' | LC_ALL=C sort) \
          <(gh release view "$TAG" --json assets --jq '.assets[] | "\(.name) \(.size)"' | LC_ALL=C sort); then
    echo "::error::올릴 파일(<)과 올라간 파일(>)의 이름이나 크기가 다르다"; exit 1
fi

gh release edit "$TAG" --draft=false --latest
echo "공개: $(gh release view "$TAG" --json url --jq .url)"
