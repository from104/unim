# UNIM 릴리스 절차

UNIM 정식 릴리스(`develop` → `main` 머지 + 태그 생성) 시 수행해야 하는 단계별 체크리스트.

> **주의**: develop → main 머지·릴리스 태그·CHANGELOG 동반 작업은
> **메인테이너(PM) + 사용자 명시 승인 없이 실행 금지**.

---

## 사전 조건

- [ ] `develop` 브랜치의 모든 PR이 머지 완료
- [ ] `cargo build --workspace` — 경고 0
- [ ] `make build` — 경고 0 (C/C++ 프론트엔드 포함)
- [ ] `cargo test --workspace` — 전체 통과
- [ ] `cargo clippy --workspace -- -D warnings` — 에러 0
- [ ] `docs/CHANGELOG-en.md` / `docs/CHANGELOG.md` — `[Unreleased]` 항목이 해당 버전으로 확정
- [ ] `CHANGELOG` 해당 버전 절에 `### 알려진 문제` / `### Known issues` 가 있다
      (릴리스 본문 맨 위로 올라가는 절이다 — 남은 제약이 없으면 절 자체를 뺀다)
- [ ] `tools/release-body.sh vX.Y.Z` 가 오류 없이 본문을 뽑는다
- [ ] 버전 번호 일관성 확인: `Cargo.toml` workspace version = CHANGELOG 최신 버전

---

## 1. 버전 범프

버전이 박히는 곳이 여러 군데다. **하나라도 빠지면 CI 가 막는다** — 아래를 한 번에 처리한다.

```bash
# workspace Cargo.toml
version = "X.Y.Z"
# crates/voice/unim-voice-engines/{sherpa-onnx,tinyasr}/Cargo.toml — 워크스페이스 밖이라 따로(unim-asr 시험이 어긋남을 잡는다)

# docs/CHANGELOG-en.md: [Unreleased] → [X.Y.Z] - YYYY-MM-DD
# docs/CHANGELOG.md: 동일 처리

# packaging/debian/changelog 새 엔트리 (X.Y.Z-1)

# packaging/rpm/unim.spec — Version: X.Y.Z + %changelog 새 항목(날짜 요일 일치 확인)
# packaging/arch/PKGBUILD — pkgver=X.Y.Z (source=()/sha256sums=() 도 버전에 맞춰 확인)
# crates/windows/unim-imm32/unim_imm32.rc — FILEVERSION/PRODUCTVERSION(콤마 표기) + 문자열 버전 4곳
# crates/linux/unim-gnome-extension/metadata.json — version(정수 아님, 문자열)

# WiX GUID/버전 재생성 — 빠뜨리면 windows-msi 의 check-wxi-guids 가 실패한다
make wxi-guids

# 도움말 HTML 재생성 — 상단 배지에 버전이 박히므로 범프 즉시 stale 이 된다.
# 빠뜨리면 linux-ci 의 check-help-html 이 실패한다
make help-html

# man 8종 .TH 버전 — Makefile/PKGBUILD/debian/ 이 경로를 그대로 참조하므로 이동 금지
grep -l "^\.TH" docs/man/*.1

# 문서 안의 버전 예시(install.sh·README·유저 가이드)도 함께 확인. X\.Y\.Z 는 직전 버전으로 바꿔 실행한다
grep -rn "X\.Y\.Z" README.md docs/README-en.md install.sh install.ps1 docs/user/ .github/workflows/
```

### 릴리스 날짜 한 번에 바꾸기

릴리스 날짜는 CHANGELOG 두 벌·`packaging/debian/changelog`·`packaging/rpm/unim.spec`·man 8종 `.TH` 에 따로 박힌다.
태그 날에 날짜가 바뀌면 아래를 한 번 돌린다(`OLD`·`NEW` 만 고친다). 요일은 `date` 가 계산한다.

```bash
VER=0.5.0 OLD=2026-12-13 NEW=2026-12-20   # NEW = 태그 치는 날
sed -i "s/^## \[$VER\] $OLD/## [$VER] $NEW/" docs/CHANGELOG-en.md docs/CHANGELOG.md
sed -i "0,/^ -- .*/s//\ -- Seo Kihyun <from104@gmail.com>  $(LC_ALL=C date -d $NEW '+%a, %d %b %Y') 09:00:00 +0900/" packaging/debian/changelog
sed -i "0,/^\* .* - $VER-1\$/s//* $(LC_ALL=C date -d $NEW '+%a %b %d %Y') from104 <from104@gmail.com> - $VER-1/" packaging/rpm/unim.spec
sed -i "1s/\"[A-Za-z]* [0-9]\{4\}\"/\"$(LC_ALL=C date -d $NEW '+%B %Y')\"/" docs/man/*.1
git diff -U0 docs/CHANGELOG*.md packaging/debian/changelog packaging/rpm/unim.spec docs/man | grep '^[+-][^+-]' | head -30   # 눈으로 확인
```

> 위 산출물들(`packaging/windows/wix/generated/guids.wxi`, `docs/help/unim-help-*.html`)은
> **생성물이지만 저장소에 커밋한다.** 재생성 후 커밋에 포함시킬 것.

---

## 2. 패키지 빌드 검증

### 2.1 Debian 패키지

```bash
make deb
# 결과: debs/*.deb
# dpkg --contents 로 설치 경로 확인
```

현재 14개 deb 패키지(`packaging/debian/control` 기준):
- `unim-common` — 데몬 + 공통 데이터(자판 프로필, 한자 데이터)
- `unim-im-gtk` — GTK3/4 IM 모듈
- `unim-im-qt` — Qt5/6 IM 플러그인
- `unim-xim` — XIM 프런트엔드
- `unim-wayland` — 순수 Wayland 프런트엔드
- `unim-desktop` — 트레이 인디케이터 + popup-service
- `unim-gui` — 아래 네 앱(설정·자판 스튜디오·타자 연습·화면 키보드)의 본체와 그리는 엔진을 담은 공유 라이브러리
- `unim-settings` — Slint 기반 정식 설정 앱
- `unim-keymap-studio` — 자판 스튜디오
- `unim-typing-practice` — 타자 연습
- `unim-osk` — 화면 키보드
- `unim-voice` — 음성 입력(선택 설치, Vulkan 빌드, 모델 별도)
- `unim-gnome` — GNOME Shell 확장(`unim-gnome-extension`)
- `unim` — 메타패키지(전체 의존)

### 2.2 RPM 패키지

```bash
make rpm
# 결과: build/rpm/RPMS/**/*.rpm
```

### 2.3 popup-service D-Bus 활성화 검증

```bash
# 설치 후
busctl --user introspect org.atit.unim.PopupService /org/atit/unim/Popup
```

### 2.4 Windows MSI (VM QA — 실기/VM 필요, 에이전트 수행 불가)

전체 절차는 [`docs/dev/windows/SMOKE_TEST.md`](../windows/SMOKE_TEST.md). 시험할 MSI 는 4.5 절의 CI 가 만든다.

- [ ] 4.9 NVDA/내레이터로 한/영 전환 통지가 실제로 읽히는지 1회 확인 (A11Y-03)

---

## 3. 문서 최종 확인

- [ ] `README.md`(한국어)·`docs/README-en.md`(영어) — 상단 shields 버전 배지(`버전-X.Y.Z-informational`·`version-X.Y.Z-informational`)와
      winget 배지(`윈겟-X.Y.Z`·`winget-X.Y.Z`, 링크 끝의 버전 폴더), 주요 신기능 갱신. 설치 예시의 `vX.Y.Z` 는 `README.md` 에만 있다
      (`README.md` 에는 영어 글을 두지 않고 `docs/README-en.md` 링크만 둔다. winget 배지는 고정 문구라 등록 전에는 링크가 열리지 않는다)
- [ ] `docs/user/user-guide/` — 신기능 반영 완료
- [ ] `docs/user/troubleshooting/` — 신규 Known Issue 반영
- [ ] `docs/user/faq/` — 버전별 신규 Q&A 추가
- [ ] `docs/man/` man 8종 전부 `.TH` **버전과 날짜(월)** 업데이트 — `unim.1`, `unim-cli.1`, `unim-indicator.1`, `unim-settings.1`, `unim-keymap-studio.1`, `unim-typing-practice.1`, `unim-osk.1`, `unim-popup-service.1`
- [ ] **날짜 정합**: CHANGELOG 두 벌 · `packaging/debian/changelog` 의 `--` 줄 ·
      `packaging/rpm/unim.spec` 의 `%changelog` 날짜(요일 일치) · man `.TH` 가 모두 같은 릴리스 날짜
- [ ] 깨진 링크 0 — 아래 한 줄로 전수 검사(`%20` 인코딩과 `packaging/debian/` 빌드 산출물은 오탐)
      ```bash
      python3 - <<'PY'
      import os,re,urllib.parse
      pat=re.compile(r'\[[^\]]*\]\(([^)#][^)]*?)\)')
      bad=[]
      for root,_,fs in os.walk('.'):
          if any(x in root for x in ('/target','/.git','/node_modules','/build','/debian/tmp','/debian/unim-','/crates/third_party')): continue
          for f in fs:
              if not f.endswith('.md'): continue
              p=os.path.join(root,f)
              for m in pat.finditer(open(p,encoding='utf-8',errors='ignore').read()):
                  l=urllib.parse.unquote(m.group(1).split('#')[0].strip())
                  if not l or l.startswith(('http','mailto:','tel:')): continue
                  if not os.path.exists(os.path.normpath(os.path.join(root,l))): bad.append((p,l))
      print(len(bad)); [print(*b) for b in bad]
      PY
      ```
- [ ] 문서 한/영 짝 누락 0 (한국어판은 접미사 없는 `이름.md`, 영어판은 `이름-en.md`. `*-en.md` 에는 짝이 되는 `이름.md` 가 있어야 하고 `*-ko.md`·`*.en.md` 는 쓰지 않는다)

---

## 4. 6매니저 하네스 최종 게이트

6개 관심 영역 모두 sign-off:

| 매니저 | 확인 항목 |
|--------|----------|
| **engine-frontend-manager** | 기능 동작, 테스트, clippy 통과 |
| **ui-manager** | i18n 키 완결, GUI 동작, 도움말 텍스트 |
| **doc-promo-manager** | 문서 한/영 짝, 링크, 릴리즈 노트 |
| **source-manager** | CHANGELOG 형식, 패키지 파일, 빌드 스크립트 |
| **user-rep-reviewer** | UX 회귀 없음, 알려진 이슈 명시 |
| **pm** | 전체 종합 + 사용자 승인 게이트 |

---

## 4.5 릴리스 직전 CI

CI 는 push 와 PR 에서 돌지 않는다. **버전 범프와 문서 확인까지 `develop` 에 들어간 뒤, `main` 머지와 태그 전에** 손으로 한 번 돌린다.
그동안 쌓인 변경이 여기서 처음 전체 검사를 받으므로, 고칠 시간을 잡고 시작한다.

```bash
git push origin develop && git fetch origin   # 올리지 않은 커밋이 있으면 옛 커밋을 검사하게 된다
for w in linux-ci windows-msi linux-deb linux-rpm; do gh workflow run $w.yml --ref develop; done
# release.yml 이 main 에 들어간 뒤로는 아래 둘이면 된다. 태그가 아니면 파일을 모으고 대조하는 데까지만 한다.
#   for w in linux-ci release; do gh workflow run $w.yml --ref develop; done

# 결과 확인 — headSha 가 아래 커밋과 같은 실행만 본다
git rev-parse origin/develop
gh run list --branch develop --event workflow_dispatch --limit 8 \
  --json workflowName,headSha,status,conclusion --jq '.[]|[.workflowName,.headSha,.status,.conclusion]|@tsv'
```

- [ ] 돌린 것이 모두 태그할 `develop` 커밋에서 성공
- [ ] `windows-msi` 의 clippy·Defender 검사·설치·타자·제거 다섯 단계는 `continue-on-error` 라 실패해도 실행이 성공으로 나온다. 각 단계의 로그를 따로 본다
- [ ] 최근 [Weekly supply chain](https://github.com/from104/unim/actions/workflows/supply-chain.yml) 실행이 성공(매주 월요일, main 과 develop 의 보안 권고)
- [ ] 여기서 나온 MSI 로 2.4 절의 VM 시험을 한다
- [ ] 실패를 고쳐 커밋이 바뀌면 영향받는 검사를 새 커밋에서 다시 돌린다

---

## 5. Git 태그 + 머지

```bash
# develop → main
git checkout main
git merge --no-ff develop -m "release: vX.Y.Z"
git diff --stat origin/develop HEAD   # 비어 있어야 한다(CI 가 검사한 내용과 같음)

# 태그
git tag -a vX.Y.Z -m "UNIM vX.Y.Z"
git push origin main --tags
```

---

## 6. GitHub Release 생성

태그를 올리면 `release.yml` 하나가 끝까지 한다. 손으로 릴리스를 만들거나 파일을 올리거나 본문을 붙여넣지 않는다.

1. `linux-deb.yml`·`linux-rpm.yml`·`windows-msi.yml` 을 불러 빌드하고 시험한다. 셋 가운데 하나라도 실패하면 릴리스는 나오지 않는다.
2. 파일을 모아 매니페스트의 개수·해시와 대조한다(`tools/ci/assemble-release.sh`).
3. 모든 파일에 [빌드 출처 증명](https://docs.github.com/en/actions/concepts/security/artifact-attestations)을 붙인다.
4. 초안에 모두 올리고, 올라간 이름과 크기를 대조한 뒤 공개한다(`tools/ci/publish-release.sh`).

### 공개하면 고칠 수 없다

저장소의 [릴리스 변경 잠금](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases)을 쓴다. 공개한 릴리스의 파일과 태그는 더하거나 바꾸거나 지울 수 없고, 릴리스를 지워도 그 태그 이름은 다시 쓸 수 없다. 본문과 제목, 최신·사전 릴리스 표시는 고칠 수 있다.

- **공개 전에 실패하면** 원인이 일시적일 때 실패한 잡만 다시 돌린다: `gh run rerun <실행 번호> --failed`. 코드를 고쳐야 하면 태그를 지우고 새 커밋에 다시 건다. 이때까지는 태그가 잠기지 않는다.
- **공개 뒤에 결함을 찾으면** 버전을 올려 새로 낸다.
- 설정 확인: `gh api repos/from104/unim/immutable-releases`

### 올라가는 파일

| 파일 | 개수 |
|---|---|
| deb (ubuntu24.04·ubuntu26.04·debian13) | 14 × 3 |
| rpm (fedora43·fedora44·el10) | 14 × 3 |
| `unim-X.Y.Z-x64.msi` | 1 |
| `SHA256SUMS-*`, 옛 이름 `SHA256SUMS`·`SHA256SUMS-rpm` | 9 |
| `unim-X.Y.Z-debug-symbols.tar` — 쓰는 법은 [debug-symbols.md](debug-symbols.md) | 1 |
| `unim-voice-engine-tinyasr-X.Y.Z-source.tar.xz` — GPL 이라 실행 파일과 함께 내는 소스(NOTICE 6절) | 1 |

deb 파일명에는 배포판 접미사가 붙는다(`unim-common_X.Y.Z-1.ubuntu24.04_amd64.deb`) — `tools/ci/build-deb.sh` 가 빌드 시점에 changelog 에 주입하며 저장소에는 커밋되지 않는다. rpm 은 `%{?dist}`(`.fc43`/`.el10`)가 같은 역할을 한다. GitHub 이 이름의 `~` 를 `.` 로 바꾸므로 업로드 전에 미리 바꿔 둔다.

본문은 `tools/release-body.sh <태그>` 가 CHANGELOG 에서 뽑는다. `알려진 문제` 절은 맨 위로 올린다. compare 링크는 이전 태그가 있어야 하므로 얕게 받으면 오류 없이 그 줄만 빠진다.

### 확인

- [ ] MSI 서명(SignPath)을 설정했으면 실행 중에 승인한다. 승인하지 않으면 서명 없는 MSI 를 내보내지 않고 멈춘다. 이때는 `--failed` 없이 실행 전체를 다시 돌려야 서명을 다시 요청한다
- [ ] `release.yml` 실행이 성공했다. `windows-msi` 의 `continue-on-error` 단계는 4.5 절처럼 로그를 따로 본다
- [ ] 릴리스 제목 아래에 `Immutable` 표시가 있다
- [ ] 본문에 CHANGELOG 절과 `Full Changelog` 링크가 있다
- [ ] 받은 파일 하나로 출처를 확인한다: `gh attestation verify unim-X.Y.Z-x64.msi --repo from104/unim`
- [ ] 0.5.1 본 MSI + 음성 MSI 를 깐 VM 에서 `install.ps1` 로 올려 「UNIM Voice Input」 이 사라지고 음성 입력이 되는지, `UNIM_VERSION='v0.5.1'` 고정 설치에서는 종전처럼 음성 질문이 뜨는지 1회 확인 — [`SMOKE_TEST.md`](../windows/SMOKE_TEST.md) 의 음성 절

---

### apt·dnf 저장소 올리기

`unim.atit.dev/linux` 의 저장소는 릴리스가 공개된 뒤(`release.yml` 성공 뒤) 릴리스를 만드는 기기(gofu)에서 올린다. 올려야 등록한 사용자가 `apt upgrade`·`dnf upgrade` 로 새 버전을 받는다.

```bash
tools/linux-repo/publish.sh vX.Y.Z            # 만들기만. 결과는 build/linux-repo/site
tools/linux-repo/publish.sh vX.Y.Z --deploy   # 만들고 배포 (공개되는 일이라 승인 뒤에)
```

- 색인과 서명만 Cloudflare Worker `unim-linux-repo` 에 올리고 꾸러미는 GitHub 릴리스에서 받게 한다. 그래서 **저장소가 가리키는 릴리스의 자산이 사라지면 업데이트가 깨진다.** 변경 잠금 뒤에 낸 릴리스는 자산을 바꿀 수 없지만 릴리스를 통째로 지우는 것은 막지 않는다.
- 랜딩 페이지(Worker `unim-landing`)와 따로 배포한다. `/linux/*` 경로만 이 Worker 가 맡는다.
- 저장소에는 최신 정식 버전만 둔다. 되돌려야 하면 사용자는 `UNIM_VERSION` 으로 고정 설치한다.
- 배포판 기준선은 릴리스의 `SHA256SUMS-<배포판><버전>` 에서 읽으므로 CI 매트릭스에 더하면 따라온다. 새 Fedora 기준선이 나오기 전까지 그보다 새 Fedora 네 판과 rawhide 는 가장 새 기준선으로 넘긴다(`_redirects`).
- 서명 열쇠는 gofu 의 `~/.config/unim-repo-signing/`(GNUPGHOME, 지문 `3A00B18EE3314EFE0927DBFDF1E8358946C021CC`)에만 있다. GitHub 에 올리지 않는다. 잃어버리면 새 열쇠로 바꾸고, 등록한 사용자는 모두 `install.sh` 를 다시 실행해야 한다.
- rpm 파일에는 서명이 없다. `repomd.xml` 의 서명과 그 안의 체크섬으로 검증한다(`gpgcheck=0`, `repo_gpgcheck=1`).

---

## 7. 홍보 발행 (선택, PM 승인 필수)

홍보 초안 위치: `docs/promo/<version>-*.md`

발행 채널:
- Reddit r/linux / r/linuxquestions
- Hacker News (Show HN)
- discuss.gnome.org
- 클리앙 / OKKY (한국어)

> 홍보글 발행은 PM 통과 + 사용자 명시 승인 필수.

---

## 릴리스 후 작업

- [ ] `develop` 브랜치에서 `[Unreleased]` 섹션 초기화 (docs/CHANGELOG-en.md, docs/CHANGELOG.md)
- [ ] 버전 번호 다음 개발 버전으로 올리기 (예: `0.3.0` → `0.4.0-dev`)
- [ ] 작업 일지 작성: `~/obsidian/생각 모음/2 Projects/ATIT/unim/일지/`
