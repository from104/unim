# 디버그 기호로 죽은 자리 찾기

배포본은 크기를 줄이려고 함수 이름과 줄 번호를 뺀다. 뺀 기호는 릴리스마다 `unim-X.Y.Z-debug-symbols.tar` 하나로 보관한다. 사용자는 받을 필요가 없다.

| 묶음 안의 파일 | 내용 |
|---|---|
| `unim-symbols-<배포판>.tar.xz` | deb 의 dbgsym, rpm 의 debuginfo 를 푼 `usr/lib/debug/` |
| `unim-symbols-windows-main.zip` | `windows-x64`·`windows-x86` 의 PDB |
| `unim-symbols-windows-voice.zip` | `unim-voice.exe` 와 TinyASR 엔진의 PDB |

기호는 같은 빌드에만 맞는다. Linux 는 build-id, Windows 는 PDB 의 GUID 로 짝을 찾는다. 버전과 배포판이 사용자의 것과 같아야 한다. 함수 이름과 줄 번호만 있고 변수 값은 볼 수 없다.

음성 인식의 C++ 라이브러리(`libtranscribe`·`libggml*`)는 Linux 에서 함수 이름만 나오고, Windows 에는 PDB 가 없다.

## Linux

```bash
V=X.Y.Z T=ubuntu26.04
gh release download v$V --repo from104/unim --pattern "*-debug-symbols.tar"
tar xf unim-$V-debug-symbols.tar && tar xf unim-$V-debug-symbols/unim-symbols-$T.tar.xz
```

사용자가 코어 덤프를 줄 수 있으면(`coredumpctl dump unim-daemon -o core`) 같은 배포판에 같은 버전을 깔고 연다.

```bash
gdb -iex "set debug-file-directory $PWD/$T/usr/lib/debug:/usr/lib/debug" \
    /usr/libexec/unim-daemon core -ex bt
```

주소만 있으면(`journalctl` 의 `unim-daemon[…+1a2b3]`) 기호 파일에서 바로 찾는다.

```bash
ID=$(readelf -n /usr/libexec/unim-daemon | sed -n '/Build ID: /{s/.*Build ID: //p;q}')
addr2line -Cfie "$T/usr/lib/debug/.build-id/${ID:0:2}/${ID:2}.debug" 0x1a2b3
```

코어 덤프에는 친 글이 들어 있을 수 있다. 받기 전에 사용자에게 알리고, 받은 것은 저장소나 공개된 곳에 올리지 않는다.

## Windows

WinDbg 에서 덤프를 열고 압축을 푼 폴더를 기호 경로에 더한다.

```
.sympath+ C:\unim-symbols\windows-x64
.reload /f
!analyze -v
```

32비트 앱 안에서 죽었으면 `windows-x86` 을 쓴다.

## 만드는 곳

- `Cargo.toml` `[profile.dist]` — 줄 번호 표까지만 만든다(`debug = "line-tables-only"`). Windows 의 음성 프로그램은 `windows-voice.yml` 의 환경 변수, Linux 의 TinyASR 엔진은 `Makefile` 의 `DIST_TINYASR_ENV` 가 같은 값을 준다
- `packaging/debian/rules`(`dh_strip`), `packaging/rpm/unim.spec`(`unim-debuginfo`) — 꾸러미에서 떼어 낸다
- `tools/ci/pack-symbols.sh` — 꾸러미의 실행 파일마다 build-id 가 같은 기호가 있는지 보고 묶는다
- `windows-msi.yml`·`windows-voice.yml` 의 「Pack debug symbols」
- `tools/ci/assemble-release.sh` — 파일 하나로 합친다

로컬의 이어 쓰기 빌드(`tools/build-linux-matrix.sh`)에는 기호가 없다. `--fresh` 로 만들면 `dist/linux/<배포판>/` 에 묶음이 함께 나온다.
