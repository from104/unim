#!/usr/bin/env bash
# GitHub 릴리스 본문 생성기
#
# 릴리스 노트를 따로 쓰지 않는다 — CHANGELOG 가 유일한 원본이고, 이 스크립트가
# 해당 버전 절을 그대로 떠서 릴리스 본문을 만든다. 그래서 릴리스 페이지와
# 저장소의 변경 이력이 어긋날 수가 없다.
#
# 본문 구성 (qcalc 와 같은 형식):
#   ## [X.Y.Z] YYYY-MM-DD
#   ### 알려진 문제        ← 읽는 사람이 먼저 봐야 하므로 맨 위로 끌어올린다
#   ### 수정됨 / 추가됨 / 변경됨
#   <details>English</details>
#   ---
#   설치 안내
#   전체 변경 이력 compare 링크
#
# 사용법: tools/release-body.sh <태그> [이전태그]
#         이전 태그를 안 주면 git 태그 목록에서 바로 앞 것을 찾는다.

set -euo pipefail

TAG="${1:?태그를 달라 (예: v0.4.1)}"
PREV="${2:-}"
VERSION="${TAG#v}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if [ -z "$PREV" ]; then
    # 현재 태그 바로 앞의 v* 태그. 첫 릴리스면 빈 값으로 남고 compare 줄을 뺀다.
    PREV=$(git -C "$ROOT" tag -l 'v*' --sort=-v:refname |
           awk -v cur="$TAG" 'found { print; exit } $0 == cur { found = 1 }')
fi

python3 - "$ROOT" "$VERSION" <<'PY'
import os, re, sys
root, version = sys.argv[1], sys.argv[2]

def section(path):
    """CHANGELOG 에서 해당 버전 절을 떼어 (제목줄, 본문) 로 돌려준다."""
    text = open(os.path.join(root, path), encoding="utf-8").read()
    m = re.search(r"^## \[%s\][^\n]*\n" % re.escape(version), text, re.M)
    if not m:
        sys.exit(f"{path} 에 [{version}] 절이 없다")
    rest = text[m.end():]
    nxt = re.search(r"^## \[", rest, re.M)
    return m.group(0).rstrip(), (rest[:nxt.start()] if nxt else rest).strip()

def known_first(body, *titles):
    """'알려진 문제' 소절을 맨 앞으로 옮긴다 — 읽는 사람이 먼저 봐야 한다."""
    blocks, cur = [], []
    for line in body.split("\n"):
        if line.startswith("### "):
            if cur: blocks.append(cur)
            cur = [line]
        else:
            cur.append(line)
    if cur: blocks.append(cur)
    known = [b for b in blocks if b and b[0][4:].strip() in titles]
    other = [b for b in blocks if b not in known]
    return "\n\n".join("\n".join(b).strip() for b in known + other if any(x.strip() for x in b))

heading, ko = section("docs/CHANGELOG.md")
_,       en = section("docs/CHANGELOG-en.md")
ko = known_first(ko, "알려진 문제", "알려진 이슈")
en = known_first(en, "Known issues")

print(heading)
print()
print(ko)
print()
print("<details>")
print("<summary>English</summary>")
print()
print(en)
print()
print("</details>")
PY

cat <<EOF

---

### 설치 / Install (Ubuntu 24.04+ / Debian 13+ / Fedora 43+ / RHEL 10, amd64)

\`\`\`bash
curl -fsSL https://raw.githubusercontent.com/from104/unim/main/install.sh | bash
\`\`\`

UNIM 저장소를 등록했으면 \`sudo apt upgrade\` 나 \`sudo dnf upgrade\` 로 올라갑니다(릴리스 직후에는 저장소에 아직 없을 수 있습니다). / With the UNIM repository registered, this version arrives with \`sudo apt upgrade\` or \`sudo dnf upgrade\` (the repository may lag shortly after a release).

버전 고정 / pin a version:

\`\`\`bash
curl -fsSL https://raw.githubusercontent.com/from104/unim/main/install.sh | UNIM_VERSION=${TAG} bash
\`\`\`

수동 설치 / manual: [SHA256SUMS](https://github.com/from104/unim/releases/download/${TAG}/SHA256SUMS) 로 검증 후 \`sudo apt install ./unim*.deb\` (Ubuntu 24.04). 다른 배포판은 \`SHA256SUMS-<배포판>\` 의 파일을 씁니다. / Ubuntu 24.04; for other distributions use the files listed in \`SHA256SUMS-<distro>\`.

### 설치 / Install (Windows 10/11, x64)

PowerShell 에서 실행하시고, 설치할 때 UAC 승인이 한 번 필요합니다. / One UAC prompt is needed.

\`\`\`powershell
irm https://raw.githubusercontent.com/from104/unim/main/install.ps1 | iex
\`\`\`

버전 고정 / pin a version:

\`\`\`powershell
\$env:UNIM_VERSION='${TAG}'; irm https://raw.githubusercontent.com/from104/unim/main/install.ps1 | iex
\`\`\`

음성 입력도 이 설치 파일에 들어 있습니다. 설정 앱에서 인식 모델을 받으면 켜집니다. 0.5.1 까지 따로 깔았던 "UNIM Voice Input" 은 자동으로 정리됩니다. / Voice input is included; it turns on once you download a recognition model in the settings app. The separate "UNIM Voice Input" of 0.5.1 or older is removed automatically.

설치하거나 올릴 때 이미 켜져 있던 앱은 다시 켜거나 로그아웃 후 다시 로그인(또는 재부팅)하세요. / Restart apps that were running during the install or upgrade, or sign out and back in (or reboot).

> 아직 코드 서명이 없어 SmartScreen 경고가 뜹니다. "추가 정보 → 실행" 으로 넘어가 주세요.

### 파일 확인 / Verify a download

파일마다 이 저장소의 GitHub Actions 에서 빌드했다는 [출처 증명](https://docs.github.com/en/actions/concepts/security/artifact-attestations)이 있습니다. / Every file has a build provenance attestation.

\`\`\`bash
gh attestation verify <파일/file> --repo from104/unim
\`\`\`

\`unim-${TAG#v}-debug-symbols.tar\` 는 개발자가 오류 위치를 찾을 때 쓰는 파일이라 설치에는 필요 없습니다. / The debug-symbols file is for developers only.

변경 이력 / Changelog: [한국어](https://github.com/from104/unim/blob/${TAG}/docs/CHANGELOG.md) · [English](https://github.com/from104/unim/blob/${TAG}/docs/CHANGELOG-en.md)
EOF

if [ -n "$PREV" ]; then
    printf '\n**전체 변경 이력 / Full Changelog**: https://github.com/from104/unim/compare/%s...%s\n' "$PREV" "$TAG"
fi
