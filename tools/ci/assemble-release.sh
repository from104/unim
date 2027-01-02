#!/usr/bin/env bash
# 릴리스에 올릴 파일을 한 폴더에 모으고 빠진 것이 없는지 본다(.github/workflows/release.yml).
# 사용법: tools/ci/assemble-release.sh <버전> <꾸러미 폴더> <기호 폴더>
# 꾸러미 폴더에는 deb·rpm·MSI 와 SHA256SUMS-* 가, 기호 폴더에는 배포판별 묶음과 Windows PDB 가 들어 있어야 한다.

set -euo pipefail

VER="${1:?버전}"; REL="${2:?꾸러미 폴더}"; SYM="${3:?기호 폴더}"
DEB_TAGS=(ubuntu24.04 ubuntu26.04 debian13)
RPM_TAGS=(fedora43 fedora44 el10)
fail() { echo "::error::$1"; exit 1; }

# 매니페스트마다 꾸러미 14개(tools/ci/build-deb.sh·build-rpm.sh 의 관문과 같은 수)와 해시를 대조한다.
for t in "${DEB_TAGS[@]}" "${RPM_TAGS[@]}"; do
    m="SHA256SUMS-$t"
    [ -f "$REL/$m" ] || fail "$m 이 없다"
    n=$(wc -l < "$REL/$m")
    [ "$n" -eq 14 ] || fail "$m 에 적힌 꾸러미가 14개가 아니다($n)"
    (cd "$REL" && sha256sum --quiet -c "$m") || fail "$m 과 파일이 다르다"
done
[ -f "$REL/unim-$VER-x64.msi" ] || fail "MSI 가 없다"
grep -qF "unim-$VER-x64.msi" "$REL/SHA256SUMS-msi" || fail "SHA256SUMS-msi 에 이 버전의 MSI 가 없다"
(cd "$REL" && sha256sum --quiet -c SHA256SUMS-msi) || fail "SHA256SUMS-msi 와 MSI 가 다르다"

# 옛 install.sh 와 바깥 스크립트가 찾는 이름.
cp "$REL/SHA256SUMS-ubuntu24.04" "$REL/SHA256SUMS"
cp "$REL/SHA256SUMS-fedora43" "$REL/SHA256SUMS-rpm"

# 디버그 기호는 파일 하나로 묶는다. 안의 것은 이미 압축돼 있다.
bundles=(unim-symbols-windows-main.zip unim-symbols-windows-voice.zip)
for t in "${DEB_TAGS[@]}" "${RPM_TAGS[@]}"; do bundles+=("unim-symbols-$t.tar.xz"); done
for b in "${bundles[@]}"; do [ -s "$SYM/$b" ] || fail "기호 묶음이 없다: $b"; done
tar -C "$SYM" -cf "$REL/unim-$VER-debug-symbols.tar" --transform "s,^,unim-$VER-debug-symbols/," \
    "${bundles[@]}"

# unim-voice-engine-tinyasr 는 GPL-3.0 이상이라 실행 파일과 같은 곳에서 소스를 낸다(NOTICE 6절).
# 상류 저장소가 사라져도 되게 의존성까지 묶는다.
D="unim-voice-engine-tinyasr-$VER-source"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
git archive --prefix="$D/" HEAD Cargo.toml LICENSE packaging/legal/NOTICE \
    packaging/legal/LICENSES/tinyasr.LICENSE crates/voice/unim-voice-api crates/voice/unim-voice-ipc \
    crates/voice/unim-voice-engines/tinyasr | tar x -C "$TMP"
(cd "$TMP/$D/crates/voice/unim-voice-engines/tinyasr" && mkdir .cargo && cargo vendor --locked > .cargo/config.toml)
tar -C "$TMP" -cf - "$D" | xz -T0 > "$REL/$D.tar.xz"

echo "릴리스 파일 $(find "$REL" -type f | wc -l)개:"
ls -l "$REL"
