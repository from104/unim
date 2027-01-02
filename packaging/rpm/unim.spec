Name:           unim
Version:        0.5.3
Release:        1%{?dist}
Summary:        Universal Next-generation Input Method Engine (Korean IME)
Summary(ko):    범용 차세대 한글 입력기 엔진

License:        MIT
URL:            https://github.com/from104/unim
Source0:        https://github.com/from104/unim/archive/v%{version}.tar.gz#/%{name}-%{version}.tar.gz

# 기호는 unim-debuginfo 하나로 모은다. tools/ci/build-rpm.sh 가 꺼내 symbols/ 로 묶고 rpms/ 에는 넣지 않는다.
# 줄 번호 표만 만들므로 debugsource 는 없고, 사용자 꾸러미가 커지지 않게 minidebuginfo 도 끈다.
%undefine _debugsource_packages
%undefine _debuginfo_subpackages
%undefine _include_minidebuginfo
# 이어 쓰기 빌드(release)에는 기호가 없다.
%if "%{getenv:UNIM_BUILD_CACHE}" != ""
%global debug_package %{nil}
%endif
# 배포본은 작게(dist), 로컬 매트릭스의 이어 쓰기 빌드는 빠르게(release) — Cargo.toml 의 [profile.dist].
%global unim_profile %(if [ -n "$UNIM_BUILD_CACHE" ]; then echo release; else echo dist; fi)
# /usr/lib/unim-voice 는 unim-voice 안에서만 쓰는 음성 엔진 라이브러리다 — 다른 꾸러미가 기대지 않게 알리지 않는다.
# /usr/lib/unim 은 UNIM 프로그램들만 여는 공유 라이브러리다.
%global __provides_exclude_from ^%{_prefix}/lib/unim(-voice)?/.*$
%global __requires_exclude ^lib(transcribe|ggml|ggml-base)\\.so.*$

# ─── BuildRequires ────────────────────────────────────────────────────────────
# packaging/debian/control:5-23 Build-Depends 의 Fedora 미러.
# qt6-declarative-dev 는 저장소 내 사용처가 없는 잔존 의존(unim-gui-qt 제거
# 이후)이라 도입하지 않는다. libqt6dbus6 은 qt6-qtbase 본체가 번들.
BuildRequires:  gcc
BuildRequires:  gcc-c++
BuildRequires:  make
BuildRequires:  cmake
BuildRequires:  pkgconf-pkg-config
BuildRequires:  chrpath
BuildRequires:  python3
# msgfmt — make gnome-extension 의 .po → .mo 컴파일. 부재 시 Makefile 가드가
# 무음 스킵하여 unim-gnome 이 번역 없이 포장되므로 반드시 명시한다.
BuildRequires:  gettext
# slint 1.19(설정·키맵 스튜디오·타자 연습)는 Rust 1.95+. Fedora 43·44(1.100), EL10(1.97) 충족(2026-12-19 확인).
BuildRequires:  rust >= 1.95
BuildRequires:  cargo >= 1.95
# sherpa-onnx 정적 라이브러리 받기·풀기(tools/fetch-sherpa-onnx.sh)
BuildRequires:  curl
BuildRequires:  bzip2
BuildRequires:  tar
BuildRequires:  glib2-devel
BuildRequires:  dbus-devel
BuildRequires:  gtk3-devel
# slint 1.19 의 글꼴 탐색(fontique)이 libfontconfig 를 직접 링크한다.
BuildRequires:  fontconfig-devel
BuildRequires:  gtk4-devel
BuildRequires:  libadwaita-devel
BuildRequires:  qt5-qtbase-devel
BuildRequires:  qt5-qtbase-private-devel
BuildRequires:  qt6-qtbase-devel
BuildRequires:  qt6-qtbase-private-devel
BuildRequires:  wayland-devel
BuildRequires:  libxkbcommon-devel
BuildRequires:  libX11-devel
BuildRequires:  libxcb-devel
# unim-voice(별도 선택 패키지)의 Vulkan 빌드 — packaging/debian/control 의 glslc·
# spirv-headers·libvulkan-dev 미러.
BuildRequires:  glslc
BuildRequires:  spirv-headers-devel
BuildRequires:  vulkan-loader-devel

# ─── Meta-package Requires (main `unim` rpm is the meta) ─────────────────────
# packaging/debian/control:210-219 미러 (indicator/popup-service → desktop 통합,
# settings/keymap-studio/typing-practice/osk 추가).
Requires:       %{name}-common = %{version}-%{release}
Requires:       %{name}-im-gtk = %{version}-%{release}
Requires:       %{name}-im-qt = %{version}-%{release}
Requires:       %{name}-xim = %{version}-%{release}
Requires:       %{name}-wayland = %{version}-%{release}
Requires:       %{name}-desktop = %{version}-%{release}
Requires:       %{name}-settings = %{version}-%{release}
Requires:       %{name}-keymap-studio = %{version}-%{release}
Requires:       %{name}-typing-practice = %{version}-%{release}
Requires:       %{name}-osk = %{version}-%{release}
Requires:       %{name}-gnome = %{version}-%{release}
# 음성 입력은 선택 설치 — 메타 패키지가 끌어오지 않는다.
Suggests:       %{name}-voice = %{version}-%{release}

%description
UNIM (Universal Next-generation Input Method) is a modular Korean Input Method
Engine written in Rust. It supports the Dubeolsik (2-bul) and Sebeolsik (3-bul
390/391/no-shift/Ahnmatae) keyboard layouts, moachigi (chord-based) input,
automatic Korean/English typo correction (AutoTypeFix), Hanja conversion with
bookmarks, and special-character/emoji popups.

Frontends: GTK3/4 IM modules, Qt5/6 platform input context plugins, XIM (X11),
Wayland input-method-v2/v1, and a GNOME Shell extension.

%description -l ko
UNIM은 Rust로 작성된 모듈형 한글 입력기 엔진입니다. 두벌식 및 세벌식
(390/391/NoShift/안마태) 배열, 모아치기(코드 기반) 입력, 자동 한영 오타 교정
(AutoTypeFix), 한자 변환(즐겨찾기 포함), 특수문자/이모지 팝업을 지원합니다.

프론트엔드: GTK3/4 IM 모듈, Qt5/6 플랫폼 입력 컨텍스트 플러그인, XIM(X11),
Wayland input-method-v2/v1, GNOME Shell 확장.

# ─── Subpackages ─────────────────────────────────────────────────────────────

%package common
Summary:        UNIM Korean IME — core engine, daemon, CLI, shared library
Summary(ko):    UNIM 한글 입력기 — 핵심 엔진, 데몬, CLI, 공유 라이브러리
Requires:       dbus
# packaging/debian/control:36-37 미러. im-config 는 Debian 전용이라 Fedora 미선언
# (imsettings 런타임 통합은 미구현 — 알려진 갭). 비프 도구는 rich dep.
# [요검증 → linux-rpm.yml 리허설의 repoquery 게이트가 확정]
Recommends:     google-noto-sans-cjk-fonts
Recommends:     (pulseaudio-utils or alsa-utils)

%description common
Core components required by every UNIM installation:
  * libunim_capi shared library (stable C-API consumed by IM modules)
  * unim-daemon — central engine, D-Bus session-activated
  * unim-cli — unified command-line interface (incl. config subcommand)
  * D-Bus service file, icons, im-config integration data, man pages

%description common -l ko
모든 UNIM 설치에 필요한 핵심 구성요소:
  * libunim_capi 공유 라이브러리
  * unim-daemon — 중앙 엔진 (D-Bus 세션 활성화)
  * unim-cli — 통합 커맨드라인 인터페이스
  * D-Bus 서비스 파일, 아이콘, im-config 데이터, man 페이지

%package im-gtk
Summary:        UNIM Korean IME — GTK3/GTK4 input method modules
Summary(ko):    UNIM 한글 입력기 — GTK3/GTK4 입력 메서드 모듈
Requires:       %{name}-common%{?_isa} = %{version}-%{release}
# packaging/debian/control:60 'unim-xim | unim-wayland' 미러 (rpm rich dependency).
Recommends:     (%{name}-xim or %{name}-wayland)

%description im-gtk
GTK3 and GTK4 input method modules. Enables Korean typing in every GTK-based
application (GNOME, Xfce, MATE, Cinnamon, GIMP, Inkscape, etc.).

%description im-gtk -l ko
GTK3/GTK4 입력 메서드 모듈. GTK 기반 애플리케이션에서 한글 입력을 활성화합니다.

%package im-qt
Summary:        UNIM Korean IME — Qt5/Qt6 platform input context plugins
Summary(ko):    UNIM 한글 입력기 — Qt5/Qt6 플랫폼 입력 컨텍스트 플러그인
Requires:       %{name}-common%{?_isa} = %{version}-%{release}
Recommends:     (%{name}-xim or %{name}-wayland)

%description im-qt
Qt5 and Qt6 platform input context plugins. Enables Korean typing in every
Qt-based application (KDE Plasma, Telegram Desktop, Qt Creator, etc.).

%description im-qt -l ko
Qt5/Qt6 플랫폼 입력 컨텍스트 플러그인. Qt 기반 애플리케이션에서 한글 입력을 활성화합니다.

%package xim
Summary:        UNIM Korean IME — XIM protocol frontend (X11)
Summary(ko):    UNIM 한글 입력기 — XIM 프로토콜 프론트엔드 (X11)
Requires:       %{name}-common%{?_isa} = %{version}-%{release}

%description xim
X11 XIM protocol server. Required in X11 sessions and for legacy applications
that only speak XIM (xterm, emacs -nw, Java/AWT apps, etc.).

%description xim -l ko
X11 XIM 프로토콜 서버. X11 세션 및 XIM만 지원하는 레거시 애플리케이션용.

%package wayland
Summary:        UNIM Korean IME — Wayland input-method frontend
Summary(ko):    UNIM 한글 입력기 — Wayland 입력 메서드 프론트엔드
Requires:       %{name}-common%{?_isa} = %{version}-%{release}

%description wayland
Wayland input method client: input-method-v2 + virtual-keyboard-v1 on wlroots
compositors, input-method-v1 on KDE Plasma (select UNIM under System Settings →
Keyboard → Virtual Keyboard).
Required in pure Wayland sessions (KDE Plasma Wayland, Sway, Hyprland, etc.).

%description wayland -l ko
Wayland 입력기 클라이언트. wlroots 계열은 input-method-v2 + virtual-keyboard-v1,
KDE Plasma 는 input-method-v1 (시스템 설정 → 키보드 → 가상 키보드에서 UNIM 선택).
순수 Wayland 세션(KDE Plasma Wayland, Sway, Hyprland 등)에 필요합니다.

%package desktop
Summary:        UNIM Korean IME — desktop UI (tray indicator, popups)
Summary(ko):    UNIM 한글 입력기 — 데스크톱 UI (트레이, 팝업)
Requires:       %{name}-common%{?_isa} = %{version}-%{release}
Recommends:     %{name}-im-gtk
# 구 rpm 3분할(0.3.0 spec 의 indicator / settings(GTK) / popup-service) 승계.
# packaging/debian/control:119-126 Replaces/Breaks 의 rpm 등가. 구 GTK 'settings' 는
# 동명의 신규 Slint 패키지가 정상 업그레이드로 승계하므로 여기 미기재.
Obsoletes:      %{name}-indicator < 0.4.0
Obsoletes:      %{name}-popup-service < 0.4.0
Obsoletes:      unim-gui-qt < 0.3.0

%description desktop
GTK4 desktop user-interface bundle for non-GNOME desktops (KDE Plasma, Xfce,
Cinnamon, MATE). Bundles the tray indicator (StatusNotifierItem) and the D-Bus
activated popup service for hanja/special-character/emoji popups.

%description desktop -l ko
비-GNOME 데스크톱용 GTK4 UI 번들: 트레이 인디케이터,
D-Bus 활성화 팝업 서비스(한자/특수문자/이모지).

%package gui
Summary:        UNIM Korean IME — shared library for the graphical apps
Summary(ko):    UNIM 한글 입력기 — 창을 가진 앱들의 공유 라이브러리
Requires:       %{name}-common%{?_isa} = %{version}-%{release}

%description gui
Private library holding the drawing engine (Slint, Skia) and the code of the
UNIM settings app, keymap studio, typing practice and screen keyboard. Those
packages only add a small program that opens it.

%description gui -l ko
설정 앱·키맵 스튜디오·타자 연습·화면 키보드의 본체와 그리는 엔진(Slint, Skia)을
담은 전용 라이브러리. 앱 꾸러미에는 이것을 여는 작은 실행 파일만 들어 있다.

%package settings
Summary:        UNIM Korean IME — settings app & first-run wizard (Slint)
Summary(ko):    UNIM 한글 입력기 — 설정 앱·첫 실행 마법사 (Slint)
Requires:       %{name}-common%{?_isa} = %{version}-%{release}
Requires:       %{name}-gui%{?_isa} = %{version}-%{release}
Recommends:     fontconfig
Recommends:     (xdg-desktop-portal or zenity)

%description settings
Cross-platform settings application (Slint, winit + Skia) sharing one codebase
with the Windows build. Includes the first-run wizard (--first-run,
--whats-new) and its per-login autostart gate (--first-run-if-needed).

%description settings -l ko
Windows 빌드와 코드베이스를 공유하는 크로스플랫폼 설정 앱(Slint, winit+Skia).
첫 실행 마법사(--first-run/--whats-new)와 로그인당 autostart 게이트 포함.

%package keymap-studio
Summary:        UNIM Keymap Studio — view and edit Hangul keymaps
Summary(ko):    UNIM 키맵 스튜디오 — 한글 키맵 열람·편집
Requires:       %{name}-common%{?_isa} = %{version}-%{release}
Requires:       %{name}-gui%{?_isa} = %{version}-%{release}
Recommends:     fontconfig
Recommends:     xdg-desktop-portal

%description keymap-studio
Slint tool that opens any v1/v2/v3 Hangul keymap profile, shows the
4xN key layout with per-key metadata, and edits keys, jamo combinations, rule
sets and the moachigi marker. Saves to ~/.config/unim/layouts/.

%description keymap-studio -l ko
Slint 한글 키맵 열람·편집 도구. ~/.config/unim/layouts/ 에 저장.

%package typing-practice
Summary:        UNIM Typing Practice — WPM/accuracy/heatmap on any Hangul keymap
Summary(ko):    UNIM 타자 연습 — WPM/정확도/히트맵
Requires:       %{name}-common%{?_isa} = %{version}-%{release}
Requires:       %{name}-gui%{?_isa} = %{version}-%{release}
Recommends:     fontconfig
Recommends:     (xdg-desktop-portal or zenity)

%description typing-practice
Slint typing-practice tool for the currently selected UNIM Hangul
keymap: live WPM, CPM, accuracy, error rate and a per-key error heatmap.

%description typing-practice -l ko
현재 선택된 UNIM 한글 키맵으로 타자 연습: WPM/CPM/정확도/오타율/히트맵.

%package osk
Summary:        UNIM Screen Keyboard — accessible on-screen Hangul keyboard
Summary(ko):    UNIM 화면 키보드 — 접근성을 갖춘 한글 화면 키보드
Requires:       %{name}-common%{?_isa} = %{version}-%{release}
Requires:       %{name}-gui%{?_isa} = %{version}-%{release}
Recommends:     fontconfig

%description osk
On-screen keyboard that presses keys for the application in use, so text
goes through UNIM as from a physical keyboard. Mouse, touch, dwell click,
switch scanning and gamepads are supported. GNOME on Wayland also needs
the UNIM GNOME extension.

%description osk -l ko
쓰던 앱에 글쇠를 보내는 화면 키보드. 마우스·터치·머무르기 클릭·스위치
스캔·게임패드로 누른다. GNOME Wayland 에서는 UNIM 확장이 함께 필요하다.

%package voice
Summary:        UNIM voice input — offline speech-to-text typing (optional)
Summary(ko):    UNIM 음성 입력 — 오프라인 받아쓰기 (선택 설치)
# unim-voice-engine-tinyasr 만 GPL 이다(별도 프로그램).
License:        MIT AND GPL-3.0-or-later
Requires:       %{name}-common%{?_isa} = %{version}-%{release}
# packaging/debian/control 의 'mesa-vulkan-drivers | vulkan-icd' 미러. GPU 가 없으면 CPU.
Recommends:     mesa-vulkan-drivers

%description voice
Optional voice input for UNIM: press the voice hotkey, speak, and the recognized
Korean text is typed into the focused field. Recognition runs entirely on this
machine and uses the GPU through Vulkan when available, falling back to the CPU.
The speech models (about 40 MB to 1.4 GB) are NOT included — download it separately into
~/.local/share/unim/models/. The main `unim` package does not install this one.

%description voice -l ko
UNIM 음성 입력(선택 설치): 단축키를 누르고 말하면 인식된 한국어가 입력창에
입력됩니다. 인식은 전부 이 기기에서 하며 GPU(Vulkan)가 있으면 쓰고 없으면
CPU 로 내려갑니다. 음성 모델(약 40MB~1.4GB)은 포함하지 않습니다 — 따로 받아
~/.local/share/unim/models/ 에 두세요. `unim` 메타 패키지는 이것을 설치하지 않습니다.

%package gnome
Summary:        UNIM Korean IME — GNOME Shell extension
Summary(ko):    UNIM 한글 입력기 — GNOME Shell 확장
BuildArch:      noarch
# packaging/debian/control:193-196 미러: common + desktop + gnome-shell.
Requires:       %{name}-common = %{version}-%{release}
Requires:       %{name}-desktop = %{version}-%{release}
Requires:       gnome-shell

%description gnome
Native GNOME Shell extension. Adds a top-panel indicator, hotkey management,
per-app input-mode rules, and virtual keyboard / preedit overlay on Wayland.

%description gnome -l ko
네이티브 GNOME Shell 확장. 상단 패널 인디케이터, 단축키 관리, 앱별 입력 모드 규칙 제공.

# ─── Build & Install ─────────────────────────────────────────────────────────

%prep
%autosetup -n %{name}-%{version}
# 로컬 매트릭스(tools/build-linux-matrix.sh)만 지난 컴파일 결과를 잇는다. CI 와 배포본은 늘 처음부터.
[ -z "${UNIM_BUILD_CACHE:-}" ] || python3 tools/ci/build-cache.py "$UNIM_BUILD_CACHE"

%build
# 배포판 기본 RUSTFLAGS 는 디버그 정보를 끝까지 만든다(-Cdebuginfo=2). deb 와 같이 줄 번호 표까지만
# 만들고, 이어 쓰기 빌드에서는 만들지 않는다. 뒤에 온 값이 이긴다.
export RUSTFLAGS="${RUSTFLAGS:-} -Cdebuginfo=$([ -n "${UNIM_BUILD_CACHE:-}" ] && echo 0 || echo line-tables-only)"
# packaging/debian/rules:62-63 미러: make build + make gnome-extension.
# MULTIARCH= 강제: Fedora 에는 dpkg-architecture 가 없고 gcc -print-multiarch 도
# 빈 값이지만(Makefile:16-25 → REAL_LIBDIR=LIBDIR), 환경 편차에 흔들리지 않게
# 명시적으로 비워 REAL_LIBDIR == %%{_libdir}(/usr/lib64) 를 결정론화한다.
%make_build MULTIARCH= \
            PROFILE=%{unim_profile} \
            PREFIX=%{_prefix} \
            LIBDIR=%{_libdir} \
            LIBEXECDIR=%{_libexecdir} \
            BINDIR=%{_bindir} \
            DATADIR=%{_datadir} \
            SYSCONFDIR=%{_sysconfdir} \
            INCLUDEDIR=%{_includedir} \
            CARGO_WS_EXTRA="--exclude unim-voice --exclude unim-voice-engine-transcribe-cpp" \
            build gnome-extension
# unim-voice 는 별도 패키지 — Vulkan(GPU) 으로 따로 빌드한다 (packaging/debian/rules 미러).
%make_build MULTIARCH= PROFILE=%{unim_profile} build-voice

%install
%make_install MULTIARCH= \
              PROFILE=%{unim_profile} \
              PREFIX=%{_prefix} \
              LIBDIR=%{_libdir} \
              LIBEXECDIR=%{_libexecdir} \
              BINDIR=%{_bindir} \
              DATADIR=%{_datadir} \
              SYSCONFDIR=%{_sysconfdir} \
              INCLUDEDIR=%{_includedir}
make install-voice PROFILE=%{unim_profile} DESTDIR=%{buildroot} MULTIARCH= PREFIX=%{_prefix} \
     BINDIR=%{_bindir} DATADIR=%{_datadir}
# packaging/debian/rules:71-76 미러 — 잔존 RUNPATH 제거 (check-rpaths 방어).
find %{buildroot} -type f \( -name '*.so' -o -name '*.so.*' \) \
     -not -path '*/lib/unim-voice/*' -exec chrpath -d {} + 2>/dev/null || :

# ─── Scriptlets ──────────────────────────────────────────────────────────────
# GTK3 immodule 캐시: Fedora gtk3 는 %%{_libdir}/gtk-3.0/3.0.0/immodules 파일
# 트리거로 gtk-query-immodules-3.0-64 를 자동 실행하므로 deb 의
# unim-im-gtk.postinst/postrm 대응 %%post/%%postun 이 불필요하다.
# [요검증 → 리허설: rpm -q --filetriggers gtk3] 아이콘/desktop 파일도 Fedora
# 파일트리거가 처리. 아래는 deb *.prerm 의 pkill 미러 — rpm %%preun 은
# erase($1=0)와 upgrade 시 구패키지 측($1=1) 모두 실행된다. **M-30**: upgrade
# 시($1=1)에도 죽이면 재연결 수단이 없는 프런트엔드가 그대로 남아 dnf upgrade
# 마다 입력이 정지한다 — deb 쪽도 remove 전용으로 축소했으므로(M-30) 여기서도
# erase($1=0) 로만 한정한다. pkill(procps-ng) 부재는 || : 로 무해.

# 로그인해 있는 GNOME Shell 의 적재기(loader.js)에 새 판이 다 깔렸음을 알린다
# (deb 의 unim-gnome.postinst 와 같다). 옛 패키지 파일까지 지워진 뒤인 posttrans 에서 한다.
%posttrans gnome
touch /run/unim-gnome-reload 2>/dev/null || :

# 음성만 따로 올린 때에도 도는 옛 음성 서비스를 바꾸게 한다.
%posttrans voice
touch /run/unim-gnome-reload 2>/dev/null || :

# M-30: %%preun 이 erase($1=0) 전용으로 축소돼 dnf upgrade 중에는 구 버전
# unim-daemon 을 죽이지 않으므로, 새 버전 IM 모듈(.so)이 새로 뜨는 앱에 로드되는
# 동안 구 데몬이 재로그인 전까지 계속 떠 있는 혼합 버전 상태가 된다. 지금은 D-Bus
# 계약이 0.3.x↔0.4.0 호환이라 즉시 문제는 아니지만, 안내 없이 넘어가면 다음
# 릴리스에서 메서드가 하나라도 추가될 때 조용한 오작동이 된다. $1 >= 2 는 업그레이드
# (신규 설치 후 구버전이 이미 하나 이상 존재)를 뜻한다.
%post common
if [ "$1" -ge 2 ]; then
    echo "unim-common: UNIM 이(가) 업데이트되었습니다. GNOME 에서 0.5.2 이상을 쓰던 중이면 잠시 뒤 새 버전으로 바뀝니다. 그 밖에는 재로그인하세요." >&2
    echo "unim-common: UNIM has been updated. On GNOME, sessions already running 0.5.2 or later switch by themselves shortly. Otherwise, log out and back in." >&2
fi

%preun common
if [ "$1" -eq 0 ]; then
    _user="$(logname 2>/dev/null || echo root)"
    pkill -u "$_user" -x unim-daemon 2>/dev/null || :
fi

%preun desktop
if [ "$1" -eq 0 ]; then
    _user="$(logname 2>/dev/null || echo root)"
    pkill -u "$_user" -x unim-indicator 2>/dev/null || :
fi

%preun settings
if [ "$1" -eq 0 ]; then
    _user="$(logname 2>/dev/null || echo root)"
    # comm "unim-settings"(13자)는 procps 15자 절단에 안전 → -x 정확 매치.
    pkill -u "$_user" -x unim-settings 2>/dev/null || :
fi

%preun wayland
if [ "$1" -eq 0 ]; then
    _user="$(logname 2>/dev/null || echo root)"
    pkill -u "$_user" -x unim-wayland 2>/dev/null || :
fi

%preun xim
if [ "$1" -eq 0 ]; then
    _user="$(logname 2>/dev/null || echo root)"
    pkill -u "$_user" -x unim-xim 2>/dev/null || :
fi

# M-05: 제거 시 im-config/xinputrc 롤백 안내(경고만) — deb 의
# packaging/debian/unim-common.postrm 과 동일 근거. %%postun 은 root 권한으로 로그인
# 세션 밖에서 실행되어 사용자 세션 상태를 알 수 없고 다른 IME 설정을 잘못
# 건드릴 위험이 있어 `im-config -n auto` 를 여기서 자동 실행하지 않는다.
%postun common
if [ "$1" -eq 0 ]; then
    if command -v im-config >/dev/null 2>&1; then
        echo "unim-common: UNIM 제거됨 — 기본 입력기가 여전히 unim 으로 지정돼 있다면" >&2
        echo "  다음 로그인 세션에서 'im-config -n auto' 를 실행해 되돌리세요." >&2
    else
        echo "unim-common: UNIM 제거됨 — ~/.xinputrc 에 'run_im unim' 이 남아있다면" >&2
        echo "  직접 편집하거나 삭제해 다른 입력기가 다시 뜨도록 하세요." >&2
    fi
fi

# ─── %files ──────────────────────────────────────────────────────────────────

%files common
# M-28: deb 는 unim-common.docs 로 NOTICE·packaging/legal/LICENSES/*(BSD-3 hanja 사전·Unicode
# CLDR 서드파티 고지)를 이미 동봉한다 — rpm 도 동일하게 맞춘다.
%license LICENSE packaging/legal/NOTICE packaging/legal/LICENSES/*
%doc README.md docs/README-en.md
%{_libdir}/libunim_capi.so
%{_libdir}/libunim_capi.so.0
%{_libdir}/libunim_capi.so.0.1.0
%{_includedir}/unim.h
%{_bindir}/unim-cli
%dir %{_prefix}/lib/unim
%{_prefix}/lib/unim/libunim_base.so
%{_prefix}/lib/unim/hanja.bin
%{_libexecdir}/unim-daemon
%{_datadir}/dbus-1/services/org.atit.unim.InputMethod.service
%{_datadir}/im-config/data/25_unim.conf
%{_datadir}/im-config/data/25_unim.rc
%{_sysconfdir}/xdg/autostart/unim-daemon.desktop
%{_mandir}/man1/unim.1*
%{_mandir}/man1/unim-cli.1*
%{_datadir}/icons/hicolor/scalable/apps/unim-korean.svg
%{_datadir}/icons/hicolor/scalable/apps/unim-english.svg
%{_datadir}/icons/hicolor/scalable/apps/unim-korean-symbolic.svg
%{_datadir}/icons/hicolor/scalable/apps/unim-english-symbolic.svg
# 오프라인 도움말 HTML — %%install 의 %%make_install 이 install-core 에서 함께 설치하므로
# 별도 install 지시가 불필요하다. 디렉터리도 이 패키지 소유(다른 서브패키지가
# %%{_datadir}/unim 을 쓰지 않는다).
%dir %{_datadir}/unim
%dir %{_datadir}/unim/help
%{_datadir}/unim/help/unim-help-ko.html
%{_datadir}/unim/help/unim-help-en.html

%files im-gtk
%{_libdir}/gtk-3.0/3.0.0/immodules/im-unim.so
%{_libdir}/gtk-4.0/4.0.0/immodules/libim-unim.so

%files im-qt
%{_libdir}/qt5/plugins/platforminputcontexts/libunim.so
%{_libdir}/qt6/plugins/platforminputcontexts/libunim.so

%files xim
%{_libexecdir}/unim-xim

%files wayland
%{_libexecdir}/unim-wayland
%{_datadir}/applications/io.github.from104.unim.Wayland.desktop

%files desktop
%{_bindir}/unim-indicator
%{_prefix}/lib/unim/libunim_desktop.so
%{_sysconfdir}/xdg/autostart/io.github.from104.unim.Indicator.desktop
%{_datadir}/icons/hicolor/scalable/apps/io.github.from104.unim.Indicator.svg
%{_mandir}/man1/unim-indicator.1*
%{_bindir}/unim-popup-service
%{_datadir}/dbus-1/services/org.atit.unim.PopupService.service
%{_mandir}/man1/unim-popup-service.1*

%files gui
%{_prefix}/lib/unim/libunim_gui.so

%files settings
%{_bindir}/unim-settings
%{_datadir}/applications/io.github.from104.unim.SettingsSlint.desktop
%{_sysconfdir}/xdg/autostart/io.github.from104.unim.FirstRun.desktop
%{_datadir}/icons/hicolor/scalable/apps/io.github.from104.unim.SettingsSlint.svg
%{_mandir}/man1/unim-settings.1*

%files keymap-studio
%{_bindir}/unim-keymap-studio
%{_datadir}/applications/io.github.from104.unim.KeymapStudio.desktop
%{_datadir}/icons/hicolor/scalable/apps/io.github.from104.unim.KeymapStudio.svg
%{_mandir}/man1/unim-keymap-studio.1*

%files typing-practice
%{_bindir}/unim-typing-practice
%{_datadir}/applications/io.github.from104.unim.TypingPractice.desktop
%{_datadir}/icons/hicolor/scalable/apps/io.github.from104.unim.TypingPractice.svg
%{_mandir}/man1/unim-typing-practice.1*

%files osk
%{_bindir}/unim-osk
%{_datadir}/applications/io.github.from104.unim.ScreenKeyboard.desktop
%{_datadir}/icons/hicolor/scalable/apps/io.github.from104.unim.ScreenKeyboard.svg
%{_mandir}/man1/unim-osk.1*

%files voice
%license packaging/legal/NOTICE packaging/legal/LICENSES/transcribe-cpp.LICENSE packaging/legal/LICENSES/transcribe-cpp-THIRD-PARTY.md packaging/legal/LICENSES/sherpa-onnx.LICENSE packaging/legal/LICENSES/sherpa-onnx-THIRD-PARTY.md packaging/legal/LICENSES/tinyasr.LICENSE
%{_bindir}/unim-voice
%{_bindir}/unim-voice-engine-tinyasr
%{_prefix}/lib/unim-voice/
%{_datadir}/dbus-1/services/org.atit.unim.Voice.service

%files gnome
%{_datadir}/gnome-shell/extensions/unim-gnome@from104.github.io/

# ─── Meta-package files (main `unim` rpm is the meta — no own files) ────────
%files
# meta-package — Requires declared at top of spec, no files of its own

# ─── Changelog ───────────────────────────────────────────────────────────────

%changelog
* Fri Jan 01 2027 from104 <from104@gmail.com> - 0.5.3-1
- Screen keyboard (new package unim-osk): mouse, touch, dwell, switch
  scanning and gamepad; Ctrl+Shift+F12 shows and hides it.
- Typing with the numeric keypad: Korean phone layouts (Cheonjiin,
  Naratgul, Sky) and English; off by default, Ctrl+Shift+F11 toggles it.
- 19 more Korean layouts, galmadeuli layouts, user English layouts, adding
  layout files from the settings app, a try-typing tab in Keymap Studio.
- Tray and GNOME menus: quick selection of layouts and voice model, and
  "Restart UNIM".
- Voice input: keywords, and the small TinyASR model run by a separate
  GPL-3.0-or-later program.
- unim-cli rewritten, with --json output; existing commands and keys kept.
- Fixes: processes staying up but unresponsive after a malformed D-Bus
  message (RUSTSEC-2026-0724), hanja favorites and settings overwritten by
  concurrent writers, Ctrl+Z right after an automatic correction.

* Sun Dec 27 2026 from104 <from104@gmail.com> - 0.5.2-1
- Text snippets: abbreviation + ".." expands to registered text; settings
  page, unim-cli snippet, undo with Shift+Backspace.
- New Dubeolsik no-shift layout (ko_2bul_noshift); lone double consonants
  can be split with Space.
- Settings and user files are now JSON; YAML files from 0.5.1 and earlier
  are converted once and left in place.
- Settings app, Keymap Studio, typing practice and the GNOME extension have
  a new shared design; the GNOME extension IME is on by default in Wayland
  sessions.
- Voice input: Qwen3-ASR 0.6B model, per-model options, Zipformer and
  Dolphin removed from the catalog.
- Fixes: Ahnmatae chord input losing or scattering jamo, tray icon on non-
  GNOME desktops, Qt modules taking keys without a text field, text
  replacement racing with fast typing, GUI apps aborting without an AT-SPI
  bus.
- Build needs Rust 1.95; zbus 5, gtk4 0.11, Rust edition 2024.

* Wed Dec 16 2026 from104 <from104@gmail.com> - 0.5.1-1
- KDE Plasma 6 Wayland input through a new KWin input-method-v1 backend.
- Windows MSI now ships unim-cli, Keymap Studio and typing practice;
  per-app forced mode (app_rules) on Windows.
- Voice input: sherpa-onnx engine and engine choice; Dolphin, Zipformer
  Korean and PL-HFT dysarthric-speech models; voice split into four stages
  so stop and cancel take effect at once.
- Settings app split into topic pages; search covers every page; English
  translation now bundled.
- Keymap Studio and typing practice rewritten in Slint.
- Sebeolsik 390/391 sun-arae batchim: ㄵ is typed ㄴ+ㄴ+ㅅ and ㄿ ㄹ+ㅂ+ㅎ.
- Fixes: XIM composing jamo shown late and lost keys, composing text lost
  on focus-out (Wayland), Flatpak/Snap IBus portal path, voice bar left
  after switching input method on Windows.
- Security and leak fixes across daemon, frontends and Windows TSF: input
  contexts answer only their creator, password fields hidden from D-Bus,
  debug logs no longer record keys, UWP apps cannot read private records.

* Mon Dec 14 2026 from104 <from104@gmail.com> - 0.5.0-1
- Voice input (Linux and Windows, optional unim-voice package): speech is
  recognized on this computer only and typed into the focused field.
  Ctrl+Shift+Insert toggles it on both platforms; always-on voice bar;
  recognition model (Cohere Transcribe 2.0 or Nano) downloaded with consent in
  Settings or unim-cli; model and compute device choice. On Windows it ships
  as a separate optional MSI.
- New D-Bus method CommitExternalText for external input sources.
- Windows: "all windows share Korean/English state" (mode_sharing: Global) now
  works; sandboxed UWP apps keep their own state.
- Auto-correct no longer converts English words while they are being typed (it
  waits for Space), and follows the same composition rules as typing.
- Fixes: Ctrl shortcuts and Wayland Enter during composition, XIM composing
  text in transparent windows and Shift mid-composition, uncombinable jamo
  runs, custom layouts, GNOME Chromium repeated-jamo preedit, GNOME 50 panel
  icon errors, daemon --replace on another session bus.
- Removed the legacy GTK settings app unim-settings-gtk; use unim-settings
  (Slint) on Linux and Windows.

* Fri Nov 20 2026 from104 <from104@gmail.com> - 0.4.5-1
- Hanja: convert the word just typed, a selected Hangul word, or the word under
  the cursor in one step; hanja output format setting; per-character meanings.
- Hanja user dictionary for names and terms missing from the built-in one.
- Status notifications (toasts); toggle beeps differ in pitch and count;
  logs no longer record typed text.
- Fixes: password field status lost after an input method reset, GTK4
  selection erased by the emoji popup on GNOME, toggle stalls with the global
  mode share, hanja dictionary loaded once per input field, auto-correction
  word lists wiped after a hand edit broke their format.
- Fix: home-row letter keys swallowed while the hanja or symbol popup was open
  (they now close the popup and are typed).
- Known limitation: converting a word already written needs the app to report
  the surrounding text; with XIM, terminals and Chromium/Electron on X11 only
  the word just typed converts (see README).
* Mon Sep 21 2026 from104 <from104@gmail.com> - 0.4.4-1
- GNOME: the extension now follows the daemon across restarts; after a package
  update or `unim-daemon --replace`, Hangul input stopped working until the
  extension was toggled off and on.
* Thu Sep 10 2026 from104 <from104@gmail.com> - 0.4.3-1
- Windows: the installer no longer launches the popup renderer during silent
  installs (/qn, winget), as required by winget automated validation; the
  install script still starts it itself.

* Wed Sep 09 2026 from104 <from104@gmail.com> - 0.4.2-1
- Fix Hangul input on GNOME Shell 50 (Ubuntu 26.04).
- Show in-progress Hangul in sandboxed apps (Flatpak, Snap).
- Fix composition stalling where GTK falls back to im-xim; in-progress text
  is drawn in a small window next to the caret.
- Keep the composing syllable when settings are saved.
- Stop the XIM server from dying with the app that closes, which used to
  block XIM input in every app afterwards.
- Windows: composite keys such as Ctrl+B work while auto-English switching
  is active; character keys reach browser shortcuts in Chrome when no
  editable field has focus; one-click Explorer restart for a missing tray
  menu after an update.
- Per-distribution release builds for six distributions, newly including
  the RHEL 10 family (requires EPEL).
- unim-cli: dictionary subcommands moved to the top-level "dict" group and
  accept several words at once, with confirmation for multiple removals.
- Embed file version information in the Windows binaries to reduce
  antivirus false positives.

* Sun Aug 16 2026 from104 <from104@gmail.com> - 0.4.1-1
- Restore rpm packaging. Two defects kept 0.4.0 from producing any rpm:
  rpmbuild injects a "--" separator into MAKEFLAGS that the jemalloc build
  script swallowed, and Qt6::GuiPrivate must be requested explicitly on
  Qt 6.8+ (Fedora 43). Verified with a real Fedora 43 build.
- Fix Sticky Keys combinations (Ctrl/Alt/Shift + key) intermittently losing
  the modifier on GNOME Wayland. Keys the input method will not consume are
  passed straight through instead of being re-injected, so the latch
  survives. Shift+Home and Shift+arrow selection are fixed as well.

* Mon Aug 10 2026 from104 <from104@gmail.com> - 0.4.0-1
- Restructure to mirror the Debian 11-package layout: new unim-desktop bundle
  (replaces the indicator/settings-gtk/popup-service split), new Slint
  unim-settings (settings app + first-run wizard), new unim-keymap-studio and
  unim-typing-practice packages
- Add gettext BuildRequires so GNOME extension translations (.mo) are built
- Disable debuginfo subpackages to mirror the deb release asset policy
- Force MULTIARCH= so REAL_LIBDIR resolves to %%{_libdir} deterministically

* Tue May 19 2026 from104 <from104@gmail.com> - 0.3.0-1
- Initial RPM packaging for UNIM 0.3.0
- Moachigi v4 Atomic Window Principle chord engine
- Popup-service replaces unim-gui-qt (GTK4 unified implementation)
- XIM commit_then_preedit best-effort fix
- Ahnmatae (안마태) and Qwerty Sebeolsik v2 layouts added then cleaned up
