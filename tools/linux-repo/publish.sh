#!/usr/bin/env bash
# apt·dnf 저장소를 만들고 서명해 unim.atit.dev/linux 에 올린다.
#
#   tools/linux-repo/publish.sh v0.5.4            # 만들기만 (build/linux-repo/site)
#   tools/linux-repo/publish.sh v0.5.4 --deploy   # 만들고 배포
#
# 꾸러미는 올리지 않는다. 색인만 사이트에 두고 꾸러미는 GitHub 릴리스에서 받게 한다:
# apt 는 /linux/apt/pool/<태그>/ 요청을 302 로 넘기고, dnf 는 색인의 xml:base 를 쓴다.
# 기준선 목록은 릴리스의 SHA256SUMS-<배포판><버전> 에서, 꾸러미 목록은 그 안에서 읽는다.
#
# rpm 은 파일마다 서명하지 않는다. repomd.xml 의 서명과 그 안의 체크섬으로 검증한다
# (gpgcheck=0, repo_gpgcheck=1). apt 의 InRelease 와 같은 방식이다.
#
# 환경변수:
#   UNIM_REPO_KEY_HOME   서명 열쇠의 GNUPGHOME (기본 ~/.config/unim-repo-signing)
#   UNIM_REPO_URL        저장소 주소 (기본 https://unim.atit.dev/linux, 시험용 재정의)
#   UNIM_REPO_ASSETS     릴리스 자산을 두는 곳 (기본 ~/.cache/unim-repo)
#   UNIM_REPO_OUT        결과를 두는 곳 (기본 build/linux-repo)
set -euo pipefail

die() { echo "[linux-repo] $*" >&2; exit 1; }
say() { echo "[linux-repo] $*"; }

TAG="" DEPLOY=0
for a in "$@"; do
	case "$a" in
		--deploy) DEPLOY=1 ;;
		v*) TAG="$a" ;;
		*) die "모르는 인자: $a" ;;
	esac
done
[[ $TAG =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "태그가 필요하다 (예: v0.5.4)"

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
GH_REPO="from104/unim"
LIVE_URL="https://unim.atit.dev/linux"
URL="${UNIM_REPO_URL:-$LIVE_URL}"
ASSETS="${UNIM_REPO_ASSETS:-$HOME/.cache/unim-repo}/$TAG"
OUT="${UNIM_REPO_OUT:-$ROOT/build/linux-repo}"
RELEASE_URL="https://github.com/$GH_REPO/releases/download"
export GNUPGHOME="${UNIM_REPO_KEY_HOME:-$HOME/.config/unim-repo-signing}"

[[ -d $GNUPGHOME ]] || die "서명 열쇠가 없다: $GNUPGHOME"
mapfile -t KEYS < <(gpg --batch --with-colons --list-secret-keys 2>/dev/null | awk -F: '/^sec/{s=1} /^fpr/&&s{print $10; s=0}')
[[ ${#KEYS[@]} -eq 1 ]] || die "$GNUPGHOME 에 비밀 열쇠가 하나만 있어야 한다 (${#KEYS[@]}개)"
KEY="${KEYS[0]}"
sign() { gpg --batch --yes --local-user "$KEY" "$@"; }

if [[ $DEPLOY -eq 1 ]]; then
	[[ $URL == "$LIVE_URL" ]] || die "시험용 주소로 만든 것은 배포하지 않는다"
	latest="$(gh release view -R "$GH_REPO" --json tagName -q .tagName)"
	[[ $TAG == "$latest" ]] || die "$TAG 는 최신 정식 릴리스($latest)가 아니다"
fi

# ── 릴리스 자산 받기와 체크섬 확인 ──────────────────────────────────────────
mkdir -p "$ASSETS"
rm -f "$ASSETS"/SHA256SUMS-*
gh release download "$TAG" -R "$GH_REPO" -D "$ASSETS" -p 'SHA256SUMS-*' --clobber
BASELINES=()
for f in "$ASSETS"/SHA256SUMS-*; do
	b="${f##*/SHA256SUMS-}"
	[[ $b =~ ^(ubuntu|debian|fedora|el)[0-9.]+$ ]] && BASELINES+=("$b")
done
# 배포는 전체를 갈아 끼우므로, 릴리스가 반만 올라온 채로 만들면 그 배포판의 저장소가 사라진다.
for n in ubuntu debian fedora el; do
	[[ " ${BASELINES[*]} " == *" $n"[0-9]* ]] || die "$TAG 에 $n 매니페스트가 없다 (릴리스가 덜 올라왔는가)"
done
say "기준선: ${BASELINES[*]}"
if ! (cd "$ASSETS" && for b in "${BASELINES[@]}"; do sha256sum --quiet --strict -c "SHA256SUMS-$b" || exit 1; done) 2>/dev/null; then
	say "꾸러미를 받는다"
	gh release download "$TAG" -R "$GH_REPO" -D "$ASSETS" -p '*.deb' -p '*.rpm' --clobber
	(cd "$ASSETS" && for b in "${BASELINES[@]}"; do sha256sum --quiet --strict -c "SHA256SUMS-$b" || exit 1; done) \
		|| die "체크섬이 맞지 않는다"
fi

# ── 색인 ────────────────────────────────────────────────────────────────────
mkdir -p "$OUT"
SITE="$OUT/site"
# 앞 결과를 지우고 새로 만든다. 이 스크립트가 만든 폴더만 지운다.
if [[ -e $SITE ]]; then
	[[ -f $SITE/.unim-linux-repo ]] || die "$SITE 는 이 스크립트가 만든 폴더가 아니다"
	rm -r "$SITE"
fi
mkdir -p "$SITE/public/linux/apt" "$SITE/public/linux/rpm"
touch "$SITE/.unim-linux-repo"
cp "$HERE/wrangler.jsonc" "$SITE/"
PUB="$SITE/public/linux"

say "색인을 만든다"
docker build -q -t unim-linux-repo "$HERE" >/dev/null
docker run --rm -i --network none --user "$(id -u):$(id -g)" \
	-v "$ASSETS:/assets:ro" -v "$PUB:/out" \
	-e TAG="$TAG" -e RELEASE_URL="$RELEASE_URL" \
	unim-linux-repo bash -s -- "${BASELINES[@]}" <<'INNER'
set -euo pipefail
for b in "$@"; do
	w="$(mktemp -d)"
	awk '{print $2}' "/assets/SHA256SUMS-$b" | sed 's/^\*//' | while read -r n; do
		[[ $n =~ ^unim[A-Za-z0-9._+~-]*\.(deb|rpm)$ ]] || { echo "예상 밖의 이름: $n" >&2; exit 1; }
		cp "/assets/$n" "$w/"
	done
	case "$b" in
		ubuntu*|debian*)
			d="/out/apt/dists/$b"
			mkdir -p "$d/main/binary-amd64"
			(cd "$w" && apt-ftparchive packages .) |
				sed "s|^Filename: \./|Filename: pool/$TAG/|" >"$d/main/binary-amd64/Packages"
			gzip -9nk "$d/main/binary-amd64/Packages"
			apt-ftparchive \
				-o APT::FTPArchive::Release::Origin=UNIM \
				-o APT::FTPArchive::Release::Label=UNIM \
				-o APT::FTPArchive::Release::Suite="$b" \
				-o APT::FTPArchive::Release::Codename="$b" \
				-o APT::FTPArchive::Release::Architectures=amd64 \
				-o APT::FTPArchive::Release::Components=main \
				release "$d" >"$w/Release"
			mv "$w/Release" "$d/Release"
			;;
		fedora*|el*)
			name="${b%%[0-9]*}"
			d="/out/rpm/$name/${b#"$name"}"
			mkdir -p "$d"
			createrepo_c --quiet --no-database --general-compress-type=gz \
				--baseurl "$RELEASE_URL/$TAG/" --outputdir "$d" "$w"
			;;
	esac
	rm -r "$w"
done
INNER

# ── 서명과 등록 파일 ────────────────────────────────────────────────────────
say "서명한다 ($KEY)"
gpg --batch --armor --export "$KEY" >"$PUB/unim.asc"
echo "${TAG#v}" >"$PUB/VERSION"

newest_fedora=0
for b in "${BASELINES[@]}"; do
	case "$b" in
		ubuntu*|debian*)
			d="$PUB/apt/dists/$b"
			sign --clearsign -o "$d/InRelease" "$d/Release"
			rm "$d/Release"
			# 공개 열쇠를 Signed-By 에 담아 파일 하나로 등록을 끝낸다 (deb822).
			{
				printf '%s\n' "Types: deb" "URIs: $URL/apt" "Suites: $b" "Components: main" \
					"Architectures: amd64" "Signed-By:"
				sed -e 's/^$/./' -e 's/^/ /' "$PUB/unim.asc"
			} >"$PUB/apt/$b.sources"
			;;
		fedora*|el*)
			name="${b%%[0-9]*}" ver="${b##*[a-z]}"
			sign --armor --detach-sign "$PUB/rpm/$name/$ver/repodata/repomd.xml"
			# Fedora 는 $releasever 를 써서 배포판을 올리면 새 기준선으로 저절로 넘어간다.
			# 공개 열쇠는 install.sh 가 기기에 둔다. 주소를 적으면 dnf -y 가 바뀐 열쇠도 받아들인다.
			path="$name/$ver"
			if [[ $name == fedora ]]; then
				# shellcheck disable=SC2016  # dnf 가 푸는 변수다
				path='fedora/$releasever'
				((ver > newest_fedora)) && newest_fedora="$ver"
			fi
			cat >"$PUB/rpm/$b.repo" <<-REPO
				[unim]
				name=UNIM
				baseurl=$URL/rpm/$path/
				enabled=1
				gpgcheck=0
				repo_gpgcheck=1
				gpgkey=file:///etc/pki/rpm-gpg/RPM-GPG-KEY-unim
				skip_if_unavailable=1
			REPO
			;;
	esac
done

{
	echo "/linux/apt/pool/:tag/* $RELEASE_URL/:tag/:splat 302"
	# 아직 기준선이 없는 새 Fedora 는 가장 새 기준선을 받는다 (install.sh 의 규칙과 같다).
	if ((newest_fedora > 0)); then
		for v in $((newest_fedora + 1)) $((newest_fedora + 2)) $((newest_fedora + 3)) $((newest_fedora + 4)) rawhide; do
			echo "/linux/rpm/fedora/$v/* /linux/rpm/fedora/$newest_fedora/:splat 302"
		done
	fi
} >"$SITE/public/_redirects"

say "만들었다: $SITE ($(du -sh "$PUB" | cut -f1))"
[[ $DEPLOY -eq 1 ]] || exit 0

# ── 배포와 확인 ─────────────────────────────────────────────────────────────
# CI=1 과 빈 입력: 터미널이 없을 때 물음을 기다리며 멈추지 않게 한다.
(cd "$SITE" && CI=1 npx --yes wrangler@4.177.0 deploy </dev/null)
say "올라간 것을 확인한다"
cd "$PUB"
find . -type f -printf '%P\n' | while read -r p; do
	ok=0
	for _ in 1 2 3 4 5 6; do
		curl -fsSL "$URL/$p" 2>/dev/null </dev/null | cmp -s - "$PUB/$p" && { ok=1; break; }
		sleep 5
	done
	[[ $ok -eq 1 ]] || die "$URL/$p 가 방금 만든 것과 다르다"
done
say "배포했다: $URL ($TAG)"
