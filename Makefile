SHELL := /bin/bash

# ─────────────────────────────────────────────────────────────────────────────
# UNIM Input Method Engine - Build System
# ─────────────────────────────────────────────────────────────────────────────

PREFIX ?= /usr/local
EXEC_PREFIX ?= $(PREFIX)
BINDIR ?= $(EXEC_PREFIX)/bin
LIBDIR ?= $(EXEC_PREFIX)/lib
LIBEXECDIR ?= $(EXEC_PREFIX)/libexec
INCLUDEDIR ?= $(PREFIX)/include
DATADIR ?= $(PREFIX)/share
SYSCONFDIR ?= /etc

MULTIARCH ?= $(shell dpkg-architecture -qDEB_HOST_MULTIARCH 2>/dev/null || gcc -print-multiarch 2>/dev/null)
ifeq ($(MULTIARCH),)
    REAL_LIBDIR := $(LIBDIR)
else
    ifeq ($(PREFIX),/usr)
        REAL_LIBDIR := $(LIBDIR)/$(MULTIARCH)
    else
        REAL_LIBDIR := $(LIBDIR)
    endif
endif

GTK3_IMMODULE_DIR ?= $(REAL_LIBDIR)/gtk-3.0/3.0.0/immodules
GTK4_IMMODULE_DIR ?= $(REAL_LIBDIR)/gtk-4.0/4.0.0/immodules
QT5_PLUGIN_DIR    ?= $(REAL_LIBDIR)/qt5/plugins/platforminputcontexts
QT6_PLUGIN_DIR    ?= $(REAL_LIBDIR)/qt6/plugins/platforminputcontexts
IM_CONFIG_DATA_DIR ?= $(DATADIR)/im-config/data
DBUS_SERVICES_DIR  ?= $(DATADIR)/dbus-1/services
SYSTEMD_USER_DIR   ?= $(REAL_LIBDIR)/systemd/user

UUID := unim-gnome@from104.github.io
VERSION := $(shell sed -n 's/.*"version": "\([^"]*\)".*/\1/p' crates/linux/unim-gnome-extension/metadata.json)
ZIP_FILE := $(UUID)-$(VERSION).zip
GNOME_EXTENSION_DIR := $(DATADIR)/gnome-shell/extensions/$(UUID)

DEB_DIR := $(CURDIR)/debs
# Cargo: sudo 실행 시에도 원래 유저의 rustup cargo를 사용
_REAL_HOME := $(or $(shell [ -n "$$SUDO_USER" ] && eval echo ~$$SUDO_USER),$(HOME))
CARGO ?= $(or $(shell which cargo 2>/dev/null),$(wildcard $(_REAL_HOME)/.cargo/bin/cargo),cargo)
# build-rust 에 덧붙일 cargo 인자. deb/rpm 은 unim-voice 를 따로(Vulkan) 빌드하므로
# 중복 컴파일을 피하려고 `CARGO_WS_EXTRA="--exclude unim-voice --exclude unim-voice-engine-transcribe-cpp"` 를 넘긴다.
CARGO_WS_EXTRA ?=

# 빌드 설정. 개발은 release(이어서 빌드가 빠름), 꾸러미는 dist(LTO 로 더 작고 빠르지만 링크가 오래 걸림 — Cargo.toml).
# packaging/ 의 deb·rpm·PKGBUILD 가 dist 를 넘긴다. 로컬 매트릭스의 이어 쓰기 빌드(UNIM_BUILD_CACHE)만 release 다.
PROFILE ?= release
OUT = target/$(PROFILE)
ifeq ($(PROFILE),dist)
# 패닉은 바로 끝나므로(panic = "abort") 되감기 표가 필요 없고, 재배치 표는 줄인 꼴(RELR, glibc 2.36 이상)로 적는다.
DIST_ENV = RUSTFLAGS="$(strip $(RUSTFLAGS) -Cforce-unwind-tables=no -Clink-arg=-Wl,-z,pack-relative-relocs)"
# TinyASR 엔진은 워크스페이스 밖이라 [profile.dist] 를 쓰지 못한다. 배포본이면 기호를 남겨 꾸러미 도구가 떼게 한다.
DIST_TINYASR_ENV = CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_STRIP=false
endif
# 프로그램의 본체는 공유 라이브러리에 한 벌씩만 담고, 실행 파일은 그것을 여는 작은 파일로 만든다.
#   unim-base: 데몬·cli·XIM·Wayland, unim-desktop: 트레이·팝업(GTK4), unim-gui: 창을 가진 앱 넷(Slint)
# 한자 사전도 바이너리마다 넣지 않고 파일 하나(lib/unim/hanja.bin)로 둔다.
SHARED_APPS = unim-daemon unim-cli unim-xim unim-wayland unim-indicator unim-popup-service \
              unim-settings unim-keymap-studio unim-typing-practice unim-osk
SHARED_LIBS = libunim_base.so libunim_desktop.so libunim_gui.so
SHARED = --features "unim/hanja-file $(addsuffix /shared,$(SHARED_APPS))"
# 깔리는 자리. 실행 파일의 RUNPATH($ORIGIN/../lib/unim, 앱의 build.rs)와 맞아야 한다 — 배포판마다 다른
# REAL_LIBDIR(lib64·멀티아키)를 쓰지 않는다.
SHARED_DIR = $(dir $(patsubst %/,%,$(BINDIR)))lib/unim
export RUSTUP_HOME ?= $(_REAL_HOME)/.rustup
export CARGO_HOME ?= $(_REAL_HOME)/.cargo

# ─── Helpers ──────────────────────────────────────────────────────────────────

# Build a CMake project: $(call cmake_build,dir_path,label)
NPROC := $(shell nproc 2>/dev/null || echo 4)
define cmake_build
	@echo "  → Building $(2)..."
	@mkdir -p $(1)/build && cd $(1)/build && cmake .. && $(MAKE) -j$(NPROC) --no-print-directory
endef

# ─── Phony ───────────────────────────────────────────────────────────────────

.PHONY: all help build build-rust build-voice build-frontends build-tests clean clean-all xim-fork-diff \
        clippy clippy-windows deny \
        test-apps test-app test-apps-list check-runtime-x11 \
        gen-popup-css gen-popup-css-check \
        help-html check-help-html \
        check-gnome-api test-gnome-logic test-gtk-logic smoke-gnome-extension check-compat \
        _check-build \
        install install-core install-frontends install-icons \
        install-indicator install-settings install-popup-service install-gui install-desktop-lib uninstall-shared install-voice uninstall-voice \
        install-keymap-studio install-typing-practice install-screen-keyboard \
        install-gnome-extension install-extension install-systemd \
        uninstall uninstall-core uninstall-frontends uninstall-icons \
        uninstall-indicator uninstall-settings uninstall-popup-service \
        uninstall-keymap-studio uninstall-typing-practice uninstall-screen-keyboard \
        uninstall-gnome-extension uninstall-extension uninstall-systemd \
        enable-systemd disable-systemd status-systemd \
        gnome-extension pack enable-gnome-extension disable-gnome-extension log-gnome-extension \
        deb clean-deb rpm clean-rpm test test-dbus dev-restart \
        dev-gtk3 dev-gtk4 dev-qt5 dev-qt6 dev-core dev-daemon dev-xim dev-wayland \
        dev-indicator dev-settings dev-popup-service dev-extension dev-extension-hot \
        dev-keymap-studio dev-typing-practice dev-screen-keyboard \
        build-keymap-studio build-typing-practice build-screen-keyboard \
        check-windows build-windows clean-windows

# ─── Help ────────────────────────────────────────────────────────────────────

help:
	@echo "UNIM Build System — make [target] [PREFIX=/usr]"
	@echo ""
	@echo "  build              Full build (Rust + frontends)"
	@echo "  build-rust         Rust workspace only"
	@echo "  build-frontends    GTK3/4 + Qt5/6 IM modules"
	@echo "  build-tests        All test applications"
	@echo ""
	@echo "  install            Install all (requires sudo for system paths)"
	@echo "  uninstall          Remove all installed components"
	@echo ""
	@echo "  test-{gtk3,gtk4,qt5,qt6,xim,gnome,wayland,dbus}"
	@echo "  sandbox-{gtk3,gtk4,qt5,qt6,xim,indicator}"
	@echo ""
	@echo "  dev-{gtk3,gtk4,qt5,qt6,core,daemon,xim,wayland,indicator,settings,popup-service,extension,extension-hot,restart}"
	@echo ""
	@echo "  check-windows / build-windows / clean-windows  (WIN_TARGET=...)"
	@echo "  install-gnome-extension / uninstall-gnome-extension / pack"
	@echo "  install-systemd / enable-systemd / disable-systemd / status-systemd"
	@echo "  help-html          Regenerate docs/help/unim-help-{ko,en}.html from docs/user/"
	@echo "  clippy / clippy-windows / deny  Lint (zero warnings) and supply-chain check"
	@echo "  deb / clean / clean-all"

# ─── Build ───────────────────────────────────────────────────────────────────

all: build

build: gen-popup-css build-rust build-frontends
	@echo "✅ UNIM 전체 빌드 완료!"

# Popup CSS — design tokens (popup_tokens.toml) → GTK CSS + GNOME Shell stylesheet.
# 직접 편집 금지: 디자인 변경은 popup_tokens.toml 수정 후 `make gen-popup-css`.
gen-popup-css:
	@echo "🎨 Generating popup CSS from design tokens..."
	@python3 tools/popup-styles/gen.py

# CI guard — 토큰/template 변경 후 commit 안 한 drift 검출.
gen-popup-css-check:
	@python3 tools/popup-styles/gen.py --check

# xim 크레이트 포크가 원본에서 얼마나 벌어져 있는지 확인한다.
# 배경·상류 복귀 절차는 crates/third_party/xim/UNIM-FORK.md 참조.
xim-fork-diff:
	@if [ ! -d crates/third_party/.xim-pristine ]; then \
		echo "crates/third_party/.xim-pristine 가 없다 — 원본 사본이 있어야 비교할 수 있다."; exit 1; \
	fi
	@diff -ruN --exclude=unim-patches --exclude=UNIM-FORK.md \
		crates/third_party/.xim-pristine crates/third_party/xim \
		| grep -E "^(diff|Only in)" || echo "원본과 동일 — 포크할 이유가 없다면 지워도 된다."
	@echo "── 변경 줄수: $$(diff -ruN --exclude=unim-patches --exclude=UNIM-FORK.md \
		crates/third_party/.xim-pristine crates/third_party/xim | grep -c '^[+-][^+-]')"
	@echo "── 포크 적용 여부: $$(grep -A2 '^name = \"xim\"$$' Cargo.lock | grep -q '^source' \
		&& echo '꺼짐 (crates.io 원본 사용)' || echo '켜짐 (crates/third_party/xim 사용)')"

# 오프라인 도움말 — docs/user/{user-guide,keyboard-shortcuts,faq,troubleshooting}/
# 의 마크다운 8종을 **플랫폼 × 언어** 4장의 자족 HTML 로 병합한다.
#   docs/help/unim-help-{ko,en}.html          ← 리눅스 판 (deb/rpm)
#   docs/help/windows/unim-help-{ko,en}.html  ← 윈도우 판 (MSI)
# 판 갈림은 본문의 `<!-- @platform:... -->` 마커가 결정한다(crates/dev/unim-gen-help 모듈 문서).
# 산출물은 저장소에 커밋한다: 패키징은 파일 복사만 하므로 deb/rpm/MSI 에 이
# 생성기 의존성이 들어가지 않는다.
help-html:
	@echo "📖 Generating offline help HTML from docs/user/..."
	@$(CARGO) run --release -q -p unim-gen-help -- --root . --out docs/help

# CI guard — docs/user/**.md 를 고치고 재생성을 잊은 커밋을 잡는다.
# 추적 중인 파일의 변경(git diff)과 **새로 생긴 파일**(untracked)을 둘 다 본다.
# git diff 는 untracked 를 보고하지 않아, 판이 하나 늘었을 때 그 파일이 커밋에서
# 통째로 빠져도 가드가 조용히 통과하는 구멍이 있었다.
check-help-html: help-html
	@if ! git diff --exit-code -- docs/help/; then \
		echo ""; \
		echo "❌ docs/help/ 산출물이 docs/user/ 와 어긋났다."; \
		echo "   → make help-html 실행 후 docs/help/ 변경분을 함께 커밋할 것."; \
		exit 1; \
	fi
	@untracked=$$(git ls-files --others --exclude-standard -- docs/help/); \
	if [ -n "$$untracked" ]; then \
		echo "❌ docs/help/ 에 커밋되지 않은 신규 산출물이 있다:"; \
		echo "$$untracked" | sed 's/^/     /'; \
		echo "   → git add 로 함께 커밋할 것."; \
		exit 1; \
	fi
	@echo "✅ docs/help/ 산출물이 docs/user/ 와 일치한다."

build-rust:
	@echo "🔨 Building Rust workspace..."
	# UNIM_DATADIR: crates/apps/unim-settings/build.rs 와 crates/apps/unim-gui-common/build.rs 가 이 값을
	# 읽어 도움말 HTML 설치 경로를 컴파일 타임에 주입한다(전자는 설정앱, 후자는
	# 트레이·인디케이터의 경로 해석기). 미전달이어도 런타임 후보(③ /usr/share →
	# ④ /usr/local/share → ⑤ 실행 파일 조상의 docs/help/)가 받아내지만, 비표준
	# PREFIX(/opt/unim 등)에서는 주입이 없으면 도움말을 찾지 못한다. 두 크레이트가
	# 모두 읽으므로 워크스페이스 빌드 전체에 넘긴다.
	#
	# MAKEFLAGS= : cargo 로 내려가는 make 플래그를 끊는다. rpmbuild 의
	# `%make_build` 는 MAKEFLAGS 에 `-Otarget --jobserver-auth=… -- VAR=…` 형태로
	# `--` 구분자를 넣는데, 이 값이 tikv-jemalloc-sys 의 build.rs 까지 전달되면
	# build.rs 가 뒤에 덧붙이는 `-j` 가 `--` 뒤에 놓여 make 가 그것을 **타겟
	# 이름으로** 해석한다(`No rule to make target '-j'`). 2026-08-10 v0.4.0 에서
	# linux-rpm 잡이 이것으로 깨져 릴리스에 rpm 이 빠졌다. deb 는 `%make_build` 를
	# 안 거쳐 무사했다. cargo 는 자체 병렬성을 쓰므로 잃는 것이 없다.
	@UNIM_DATADIR=$(DATADIR) UNIM_SHARED_DIR=$(SHARED_DIR) UNIM_HANJA_OUT=$(CURDIR)/$(OUT)/hanja.bin \
	 $(DIST_ENV) MAKEFLAGS= $(CARGO) build --profile $(PROFILE) --workspace $(CARGO_WS_EXTRA) $(SHARED)
	# 빌드 폴더에서도 실행 파일의 RUNPATH($ORIGIN/../lib/unim)가 맞게 링크를 건다.
	# 링크는 하나라 마지막에 빌드한 설정(release·dist)의 것을 연다.
	@install -d target/lib/unim && for f in $(SHARED_LIBS) hanja.bin; do ln -sfn ../../$(PROFILE)/$$f target/lib/unim/$$f || exit 1; done

# 음성 입력(unim-voice) 배포용 빌드 — Vulkan(GPU) 켬. 빌드에 glslc·SPIR-V 헤더·
# libvulkan-dev 필요(voice-input-plan.md §4). GPU 가 없는 기계에서는 런타임에 CPU 로
# 내려가므로 한 바이너리로 둘 다 된다. 일반 `make build` 는 개발 편의상 GPU 없이
# 빌드한다(unim-voice 도 기본 기능으로 함께 빌드). 패키지(deb/rpm)는 반드시 이쪽.
# sherpa-onnx 엔진도 켠다(Rust 1.88+). 정적 라이브러리는 tools/fetch-sherpa-onnx.sh 가
# 받아 sha256 을 대조한다. SHERPA_ONNX_LIB_DIR 를 직접 주면 그 폴더를 쓴다.
# dynamic-backends: CPU 계산 부분을 명령어 집합(AVX2 등)마다 따로 만들어 두고 실행할 때 이 PC 에 맞는 것을 고른다
# (Windows 판과 같다). 하나로 링크하면 꾸러미 빌드(SOURCE_DATE_EPOCH)에서 ggml 이 AVX 를 모두 꺼 15배 넘게 느려진다.
# 라이브러리는 -sys 크레이트의 OUT_DIR 에 생긴다 — cargo 가 알려 준 자리로 target/lib/unim-voice 링크를 건다(Fedora 는 lib 대신 lib64)
# (복사하지 않아 옛 판 라이브러리가 섞이지 않는다). target/release 에서 본 RUNPATH($ORIGIN/../lib/unim-voice)와
# 맞아 빌드 폴더에서도 바로 뜬다.
# TinyASR 엔진은 GPL 이라 본체와 링크하지 않는 별도 프로그램으로 따로 빌드한다(voice-engine-process.md).
build-voice:
	@echo "🔨 Building unim-voice (Vulkan + sherpa-onnx)..."
	@install -d target/lib
	@lib="$${SHERPA_ONNX_LIB_DIR:-$$(bash tools/fetch-sherpa-onnx.sh)}" && \
	 SHERPA_ONNX_LIB_DIR="$$lib" $(DIST_ENV) MAKEFLAGS= $(CARGO) build --profile $(PROFILE) -p unim-voice --features vulkan,sherpa,dynamic-backends \
	   --message-format=json-render-diagnostics > target/voice-build.json
	@out=$$(sed -n '/"reason":"build-script-executed"/{/transcribe-cpp-sys/s/.*"out_dir":"\([^"]*\)".*/\1/p;}' target/voice-build.json | tail -n 1); \
	 dir="$$out/lib"; [ -e "$$dir/libtranscribe.so" ] || dir="$$out/lib64"; \
	 if [ -z "$$out" ] || [ ! -e "$$dir/libtranscribe.so" ]; then echo "❌ transcribe.cpp 라이브러리를 찾지 못했습니다: $$out"; exit 1; fi; \
	 ln -sfnT "$$dir" target/lib/unim-voice
	@echo "🔨 Building unim-voice-engine-tinyasr..."
	@cd crates/voice/unim-voice-engines/tinyasr && $(DIST_TINYASR_ENV) MAKEFLAGS= $(CARGO) build --release --locked --target-dir ../../../../target/tinyasr

build-frontends: build-rust
	@echo "🔨 Building IM Frontends..."
	$(call cmake_build,crates/linux/unim-frontends/gtk3,GTK3 IM Module)
	$(call cmake_build,crates/linux/unim-frontends/gtk4,GTK4 IM Module)
	$(call cmake_build,crates/linux/unim-frontends/qt5,Qt5 IM Plugin)
	$(call cmake_build,crates/linux/unim-frontends/qt6,Qt6 IM Plugin)

# ─── Install ─────────────────────────────────────────────────────────────────

install: _check-build install-core install-gui install-indicator install-settings install-popup-service install-keymap-studio install-typing-practice install-screen-keyboard install-frontends install-icons install-gnome-extension
	@echo "✅ UNIM 설치 완료! (PREFIX=$(PREFIX))"

# 빌드 산출물 존재 여부 확인 (sudo make install 시 빌드를 root로 실행하는 것을 방지)
_check-build:
	@if [ ! -f $(OUT)/unim-daemon ] || [ ! -f $(OUT)/libunim_base.so ] || [ ! -f $(OUT)/hanja.bin ]; then \
		echo "❌ 빌드 산출물이 없습니다. 먼저 make build 를 실행하세요."; \
		exit 1; \
	fi

install-core:
	@echo "Installing core components..."
	install -d $(DESTDIR)$(BINDIR) $(DESTDIR)$(REAL_LIBDIR) $(DESTDIR)$(LIBEXECDIR) \
	           $(DESTDIR)$(INCLUDEDIR) $(DESTDIR)$(IM_CONFIG_DATA_DIR) $(DESTDIR)$(DBUS_SERVICES_DIR) \
	           $(DESTDIR)$(SYSCONFDIR)/xdg/autostart $(DESTDIR)$(SHARED_DIR)
	# 공유 라이브러리는 실행 권한이 있어야 rpm 이 의존성을 읽는다(deb 는 dh_fixperms 가 644 로 바꾼다).
	install -m 755 $(OUT)/libunim_base.so $(DESTDIR)$(SHARED_DIR)/
	install -m 644 $(OUT)/hanja.bin $(DESTDIR)$(SHARED_DIR)/
	install -m 755 $(OUT)/libunim_capi.so $(DESTDIR)$(REAL_LIBDIR)/libunim_capi.so.0.1.0
	ln -sf libunim_capi.so.0.1.0 $(DESTDIR)$(REAL_LIBDIR)/libunim_capi.so.0
	ln -sf libunim_capi.so.0.1.0 $(DESTDIR)$(REAL_LIBDIR)/libunim_capi.so
	install -m 644 crates/core/unim-capi/include/unim.h $(DESTDIR)$(INCLUDEDIR)/
	install -m 755 $(OUT)/unim-cli $(DESTDIR)$(BINDIR)/
	install -m 755 $(OUT)/unim-daemon $(OUT)/unim-xim $(OUT)/unim-wayland $(DESTDIR)$(LIBEXECDIR)/
	install -m 644 packaging/im-config/25_unim.conf $(DESTDIR)$(IM_CONFIG_DATA_DIR)/
	sed "s|@LIBEXECDIR@|$(LIBEXECDIR)|g" packaging/im-config/25_unim.rc > $(DESTDIR)$(IM_CONFIG_DATA_DIR)/25_unim.rc && chmod 644 $(DESTDIR)$(IM_CONFIG_DATA_DIR)/25_unim.rc
	sed "s|@LIBEXECDIR@|$(LIBEXECDIR)|g" tools/org.atit.unim.InputMethod.service > $(DESTDIR)$(DBUS_SERVICES_DIR)/org.atit.unim.InputMethod.service && chmod 644 $(DESTDIR)$(DBUS_SERVICES_DIR)/org.atit.unim.InputMethod.service
	# 비-GNOME 데스크톱(KDE/XFCE/LXDE) 부팅 시 daemon 자동 시작.
	# GNOME 은 gnome-shell 이 직접 daemon 을 DBus 자동활성하므로 NotShowIn=GNOME 으로 제외.
	# daemon 이 살아있어야 popup-service kickstart 도 동작.
	install -m 644 crates/linux/unim-daemon/data/unim-daemon.desktop $(DESTDIR)$(SYSCONFDIR)/xdg/autostart/
	# KDE Plasma(KWin) 가상 키보드 설정 항목 — KWin 은 input-method-v1 을 여기서 띄운 프로세스에만 준다.
	install -d $(DESTDIR)$(DATADIR)/applications
	sed "s|@LIBEXECDIR@|$(LIBEXECDIR)|g" crates/linux/unim-frontends/wayland/data/io.github.from104.unim.Wayland.desktop.in > $(DESTDIR)$(DATADIR)/applications/io.github.from104.unim.Wayland.desktop && chmod 644 $(DESTDIR)$(DATADIR)/applications/io.github.from104.unim.Wayland.desktop
	install -d $(DESTDIR)$(PREFIX)/share/man/man1
	install -m 644 docs/man/unim.1 docs/man/unim-cli.1 \
	               docs/man/unim-indicator.1 docs/man/unim-settings.1 docs/man/unim-popup-service.1 \
	               $(DESTDIR)$(PREFIX)/share/man/man1/
	# 오프라인 도움말 HTML(ko/en). 저장소에 사전 생성·커밋된 산출물을 그대로 설치한다
	# (생성기 crates/dev/unim-gen-help 는 개발 도구라 어떤 패키지의 빌드 의존성도 아니다).
	# 트레이·GNOME 확장 양쪽이 이 경로를 참조하므로 unim-common 에 담는다.
	install -d $(DESTDIR)$(DATADIR)/unim/help
	install -m 644 docs/help/unim-help-ko.html docs/help/unim-help-en.html $(DESTDIR)$(DATADIR)/unim/help/

install-frontends:
	@echo "Installing IM modules..."
	install -d $(DESTDIR)$(GTK3_IMMODULE_DIR) $(DESTDIR)$(GTK4_IMMODULE_DIR) \
	           $(DESTDIR)$(QT5_PLUGIN_DIR) $(DESTDIR)$(QT6_PLUGIN_DIR)
	install -m 755 crates/linux/unim-frontends/gtk3/build/im-unim.so $(DESTDIR)$(GTK3_IMMODULE_DIR)/
	install -m 755 crates/linux/unim-frontends/gtk4/build/libim-unim.so $(DESTDIR)$(GTK4_IMMODULE_DIR)/
	install -m 755 crates/linux/unim-frontends/qt5/build/libunim.so $(DESTDIR)$(QT5_PLUGIN_DIR)/
	install -m 755 crates/linux/unim-frontends/qt6/build/libunim.so $(DESTDIR)$(QT6_PLUGIN_DIR)/

install-icons:
	install -d $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps
	install -m 644 packaging/icons/unim-korean.svg packaging/icons/unim-english.svg $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/
	install -m 644 packaging/icons/unim-korean-symbolic.svg packaging/icons/unim-english-symbolic.svg $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/
	install -m 644 packaging/icons/io.github.from104.unim.Indicator.svg $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/
	@# 패키지가 아닌 직접 설치(DESTDIR 없음)는 아이콘 캐시를 스스로 갱신해야 새 아이콘이 보인다.
	@# deb·rpm 은 배포판 트리거가 맡는다.
	@if [ -z "$(DESTDIR)" ] && command -v gtk-update-icon-cache >/dev/null 2>&1; then \
		gtk-update-icon-cache -q -t -f $(DATADIR)/icons/hicolor || true; \
	fi

install-indicator: install-desktop-lib
	install -d $(DESTDIR)$(BINDIR) $(DESTDIR)$(SYSCONFDIR)/xdg/autostart
	install -m 755 $(OUT)/unim-indicator $(DESTDIR)$(BINDIR)/
	install -m 644 crates/linux/unim-indicator/data/io.github.from104.unim.Indicator.desktop $(DESTDIR)$(SYSCONFDIR)/xdg/autostart/

# Slint 크로스플랫폼 설정앱 + 첫 실행 마법사 autostart (unim-settings 패키지).
# 아이콘은 원본 아트웍(packaging/icons/…Settings.svg, 단독 설치는 안 함)을 SettingsSlint app-id 로 복제.
install-settings: install-gui
	install -d $(DESTDIR)$(BINDIR) $(DESTDIR)$(DATADIR)/applications \
	           $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps \
	           $(DESTDIR)$(SYSCONFDIR)/xdg/autostart
	install -m 755 $(OUT)/unim-settings $(DESTDIR)$(BINDIR)/
	install -m 644 crates/apps/unim-settings/data/io.github.from104.unim.SettingsSlint.desktop $(DESTDIR)$(DATADIR)/applications/
	install -m 644 crates/apps/unim-settings/data/io.github.from104.unim.FirstRun.desktop $(DESTDIR)$(SYSCONFDIR)/xdg/autostart/
	install -m 644 packaging/icons/io.github.from104.unim.Settings.svg $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/io.github.from104.unim.SettingsSlint.svg

install-popup-service: install-desktop-lib
	install -d $(DESTDIR)$(BINDIR) $(DESTDIR)$(DBUS_SERVICES_DIR)
	install -m 755 $(OUT)/unim-popup-service $(DESTDIR)$(BINDIR)/
	# D-Bus auto-activation — daemon 이 PopupService 호출 시 자동 launching.
	# .xdg/autostart 의존 race(daemon 미준비 시 register_frontend NoReply 에서 stuck)
	# 를 회피한다. unim-daemon InputMethod.service 와 동일 패턴.
	sed "s|@BINDIR@|$(BINDIR)|g" tools/org.atit.unim.PopupService.service > $(DESTDIR)$(DBUS_SERVICES_DIR)/org.atit.unim.PopupService.service && chmod 644 $(DESTDIR)$(DBUS_SERVICES_DIR)/org.atit.unim.PopupService.service

# 트레이·팝업의 본체, 창을 가진 앱 넷의 본체. 데몬 쪽 본체는 install-core 가 깐다.
install-desktop-lib:
	install -d $(DESTDIR)$(SHARED_DIR)
	install -m 755 $(OUT)/libunim_desktop.so $(DESTDIR)$(SHARED_DIR)/

install-gui:
	install -d $(DESTDIR)$(SHARED_DIR)
	install -m 755 $(OUT)/libunim_gui.so $(DESTDIR)$(SHARED_DIR)/

uninstall-shared:
	rm -f $(addprefix $(DESTDIR)$(SHARED_DIR)/,$(SHARED_LIBS) hanja.bin)
	@[ ! -d $(DESTDIR)$(SHARED_DIR) ] || rmdir --ignore-fail-on-non-empty $(DESTDIR)$(SHARED_DIR)

# 음성 입력(unim-voice) — 별도 선택 설치 패키지(`unim-voice`). `install` 에는 묶지 않는다.
# 먼저 `make build-voice`(Vulkan). 모델(~886MB)은 포함하지 않는다 — 따로 받아
# ~/.local/share/unim/models/ 등에 둔다. Toggle 첫 호출 때 D-Bus 가 띄운다.
# 라이브러리 자리는 실행 파일의 RUNPATH($ORIGIN/../lib/unim-voice, crates/voice/unim-voice/build.rs)와 맞아야 한다 —
# 배포판마다 다른 REAL_LIBDIR(lib64·멀티아키)를 쓰지 않는다.
VOICE_LIB_DIR = $(dir $(patsubst %/,%,$(BINDIR)))lib/unim-voice

install-voice:
	install -d $(DESTDIR)$(BINDIR) $(DESTDIR)$(DBUS_SERVICES_DIR) $(DESTDIR)$(VOICE_LIB_DIR)
	# 실행 권한이 없으면 rpm 이 기호를 떼지 않는다.
	cd target/lib/unim-voice && install -m 755 libtranscribe.so.?.? libggml.so.? libggml-base.so.? \
	   libggml-cpu*.so libggml-vulkan.so $(abspath $(DESTDIR)$(VOICE_LIB_DIR))/
	install -m 755 $(OUT)/unim-voice $(DESTDIR)$(BINDIR)/
	install -m 755 target/tinyasr/release/unim-voice-engine-tinyasr $(DESTDIR)$(BINDIR)/
	sed "s|@BINDIR@|$(BINDIR)|g" tools/org.atit.unim.Voice.service > $(DESTDIR)$(DBUS_SERVICES_DIR)/org.atit.unim.Voice.service && chmod 644 $(DESTDIR)$(DBUS_SERVICES_DIR)/org.atit.unim.Voice.service
	@if [ -z "$(DESTDIR)" ] && [ -w /run ]; then touch /run/unim-gnome-reload; fi

uninstall-voice:
	rm -f $(DESTDIR)$(BINDIR)/unim-voice $(DESTDIR)$(BINDIR)/unim-voice-engine-tinyasr $(DESTDIR)$(DBUS_SERVICES_DIR)/org.atit.unim.Voice.service
	rm -f $(DESTDIR)$(VOICE_LIB_DIR)/libtranscribe.so* $(DESTDIR)$(VOICE_LIB_DIR)/libggml*.so*
	@[ ! -d $(DESTDIR)$(VOICE_LIB_DIR) ] || rmdir --ignore-fail-on-non-empty $(DESTDIR)$(VOICE_LIB_DIR)

install-keymap-studio: install-gui
	install -d $(DESTDIR)$(BINDIR) $(DESTDIR)$(DATADIR)/applications $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps $(DESTDIR)$(PREFIX)/share/man/man1
	install -m 755 $(OUT)/unim-keymap-studio $(DESTDIR)$(BINDIR)/
	install -m 644 crates/apps/unim-keymap-studio/data/io.github.from104.unim.KeymapStudio.desktop $(DESTDIR)$(DATADIR)/applications/
	install -m 644 packaging/icons/io.github.from104.unim.KeymapStudio.svg $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/
	install -m 644 docs/man/unim-keymap-studio.1 $(DESTDIR)$(PREFIX)/share/man/man1/

install-typing-practice: install-gui
	install -d $(DESTDIR)$(BINDIR) $(DESTDIR)$(DATADIR)/applications $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps $(DESTDIR)$(PREFIX)/share/man/man1
	install -m 755 $(OUT)/unim-typing-practice $(DESTDIR)$(BINDIR)/
	install -m 644 crates/apps/unim-typing-practice/data/io.github.from104.unim.TypingPractice.desktop $(DESTDIR)$(DATADIR)/applications/
	install -m 644 packaging/icons/io.github.from104.unim.TypingPractice.svg $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/
	install -m 644 docs/man/unim-typing-practice.1 $(DESTDIR)$(PREFIX)/share/man/man1/

install-screen-keyboard: install-gui
	install -d $(DESTDIR)$(BINDIR) $(DESTDIR)$(DATADIR)/applications $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps $(DESTDIR)$(PREFIX)/share/man/man1
	install -m 755 $(OUT)/unim-osk $(DESTDIR)$(BINDIR)/
	install -m 644 crates/apps/unim-osk/data/io.github.from104.unim.ScreenKeyboard.desktop $(DESTDIR)$(DATADIR)/applications/
	install -m 644 packaging/icons/io.github.from104.unim.ScreenKeyboard.svg $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/
	install -m 644 docs/man/unim-osk.1 $(DESTDIR)$(PREFIX)/share/man/man1/

# ─── Uninstall ───────────────────────────────────────────────────────────────

uninstall: uninstall-core uninstall-shared uninstall-indicator uninstall-settings uninstall-popup-service uninstall-keymap-studio uninstall-typing-practice uninstall-screen-keyboard uninstall-frontends uninstall-icons uninstall-gnome-extension
	@echo "✅ UNIM 제거 완료!"

uninstall-core:
	rm -f $(DESTDIR)$(REAL_LIBDIR)/libunim_capi.so $(DESTDIR)$(INCLUDEDIR)/unim.h \
	      $(DESTDIR)$(BINDIR)/unim-cli \
	      $(DESTDIR)$(LIBEXECDIR)/unim-daemon $(DESTDIR)$(LIBEXECDIR)/unim-xim $(DESTDIR)$(LIBEXECDIR)/unim-wayland \
	      $(DESTDIR)$(IM_CONFIG_DATA_DIR)/25_unim.conf $(DESTDIR)$(IM_CONFIG_DATA_DIR)/25_unim.rc \
	      $(DESTDIR)$(DBUS_SERVICES_DIR)/org.atit.unim.InputMethod.service \
	      $(DESTDIR)$(SYSCONFDIR)/xdg/autostart/unim-daemon.desktop \
	      $(DESTDIR)$(DATADIR)/applications/io.github.from104.unim.Wayland.desktop \
	      $(DESTDIR)$(PREFIX)/share/man/man1/unim.1 \
	      $(DESTDIR)$(PREFIX)/share/man/man1/unim-cli.1 \
	      $(DESTDIR)$(PREFIX)/share/man/man1/unim-indicator.1 \
	      $(DESTDIR)$(PREFIX)/share/man/man1/unim-popup-service.1 \
	      $(DESTDIR)$(DATADIR)/unim/help/unim-help-ko.html \
	      $(DESTDIR)$(DATADIR)/unim/help/unim-help-en.html
	# 도움말 전용 디렉터리는 비었을 때만 정리 (rmdir 은 비어있지 않으면 실패 → 무해).
	rmdir $(DESTDIR)$(DATADIR)/unim/help $(DESTDIR)$(DATADIR)/unim 2>/dev/null || true

uninstall-frontends:
	rm -f $(DESTDIR)$(GTK3_IMMODULE_DIR)/im-unim.so $(DESTDIR)$(GTK4_IMMODULE_DIR)/libim-unim.so \
	      $(DESTDIR)$(QT5_PLUGIN_DIR)/libunim.so $(DESTDIR)$(QT6_PLUGIN_DIR)/libunim.so

uninstall-icons:
	rm -f $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/unim-korean.svg \
	      $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/unim-english.svg \
	      $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/unim-korean-symbolic.svg \
	      $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/unim-english-symbolic.svg \
	      $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/io.github.from104.unim.Settings.svg \
	      $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/io.github.from104.unim.Indicator.svg
	@if [ -z "$(DESTDIR)" ] && command -v gtk-update-icon-cache >/dev/null 2>&1; then \
		gtk-update-icon-cache -q -t -f $(DATADIR)/icons/hicolor || true; \
	fi

uninstall-indicator:
	rm -f $(DESTDIR)$(BINDIR)/unim-indicator \
	      $(DESTDIR)$(SYSCONFDIR)/xdg/autostart/io.github.from104.unim.Indicator.desktop

uninstall-settings:
	rm -f $(DESTDIR)$(BINDIR)/unim-settings \
	      $(DESTDIR)$(DATADIR)/applications/io.github.from104.unim.SettingsSlint.desktop \
	      $(DESTDIR)$(SYSCONFDIR)/xdg/autostart/io.github.from104.unim.FirstRun.desktop \
	      $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/io.github.from104.unim.SettingsSlint.svg \
	      $(DESTDIR)$(PREFIX)/share/man/man1/unim-settings.1

uninstall-popup-service:
	rm -f $(DESTDIR)$(BINDIR)/unim-popup-service \
	      $(DESTDIR)$(DBUS_SERVICES_DIR)/org.atit.unim.PopupService.service \
	      $(DESTDIR)$(SYSCONFDIR)/xdg/autostart/unim-popup-service.desktop

uninstall-keymap-studio:
	rm -f $(DESTDIR)$(BINDIR)/unim-keymap-studio \
	      $(DESTDIR)$(DATADIR)/applications/io.github.from104.unim.KeymapStudio.desktop \
	      $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/io.github.from104.unim.KeymapStudio.svg \
	      $(DESTDIR)$(PREFIX)/share/man/man1/unim-keymap-studio.1

uninstall-typing-practice:
	rm -f $(DESTDIR)$(BINDIR)/unim-typing-practice \
	      $(DESTDIR)$(DATADIR)/applications/io.github.from104.unim.TypingPractice.desktop \
	      $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/io.github.from104.unim.TypingPractice.svg \
	      $(DESTDIR)$(PREFIX)/share/man/man1/unim-typing-practice.1

uninstall-screen-keyboard:
	rm -f $(DESTDIR)$(BINDIR)/unim-osk \
	      $(DESTDIR)$(DATADIR)/applications/io.github.from104.unim.ScreenKeyboard.desktop \
	      $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/io.github.from104.unim.ScreenKeyboard.svg \
	      $(DESTDIR)$(PREFIX)/share/man/man1/unim-osk.1

# ─── Systemd ─────────────────────────────────────────────────────────────────

install-systemd:
	install -d $(DESTDIR)$(SYSTEMD_USER_DIR)
	sed "s|@LIBEXECDIR@|$(LIBEXECDIR)|g" tools/unim-daemon.service > $(DESTDIR)$(SYSTEMD_USER_DIR)/unim-daemon.service
	chmod 644 $(DESTDIR)$(SYSTEMD_USER_DIR)/unim-daemon.service
	@echo "✅ Run: systemctl --user daemon-reload && systemctl --user enable --now unim-daemon.service"

uninstall-systemd:
	rm -f $(DESTDIR)$(SYSTEMD_USER_DIR)/unim-daemon.service

enable-systemd:
	systemctl --user daemon-reload && systemctl --user enable --now unim-daemon.service
	@systemctl --user status unim-daemon.service --no-pager

disable-systemd:
	systemctl --user disable --now unim-daemon.service

status-systemd:
	@systemctl --user status unim-daemon.service --no-pager || true
	@journalctl --user -u unim-daemon.service -n 10 --no-pager || true

# ─── GNOME Extension ─────────────────────────────────────────────────────────

gnome-extension:
	@mkdir -p crates/linux/unim-gnome-extension/icons
	@cp -f packaging/icons/unim-korean.svg packaging/icons/unim-english.svg packaging/icons/unim-disabled.svg crates/linux/unim-gnome-extension/icons/ 2>/dev/null \
		|| (sudo chown -R $(shell id -u):$(shell id -g) crates/linux/unim-gnome-extension/icons/ && \
		    cp -f packaging/icons/unim-korean.svg packaging/icons/unim-english.svg packaging/icons/unim-disabled.svg crates/linux/unim-gnome-extension/icons/)
	@# schemas/ may be root-owned from a previous sudo install — reclaim before glib-compile.
	@if [ -d crates/linux/unim-gnome-extension/schemas ] && [ ! -w crates/linux/unim-gnome-extension/schemas ]; then \
		sudo chown -R $(shell id -u):$(shell id -g) crates/linux/unim-gnome-extension/schemas; \
	fi
	@glib-compile-schemas crates/linux/unim-gnome-extension/schemas 2>/dev/null || true
	@# locale/ likewise — reclaim ownership before msgfmt writes .mo files.
	@if [ -d crates/linux/unim-gnome-extension/locale ] && [ ! -w crates/linux/unim-gnome-extension/locale ]; then \
		sudo chown -R $(shell id -u):$(shell id -g) crates/linux/unim-gnome-extension/locale; \
	fi
	@if command -v msgfmt >/dev/null 2>&1; then \
		for po in crates/linux/unim-gnome-extension/po/*.po; do \
			lang=$$(basename $$po .po); \
			mkdir -p crates/linux/unim-gnome-extension/locale/$$lang/LC_MESSAGES; \
			if [ -e crates/linux/unim-gnome-extension/locale/$$lang/LC_MESSAGES/$(UUID).mo ] && \
			   [ ! -w crates/linux/unim-gnome-extension/locale/$$lang/LC_MESSAGES/$(UUID).mo ]; then \
				sudo chown $(shell id -u):$(shell id -g) crates/linux/unim-gnome-extension/locale/$$lang/LC_MESSAGES/$(UUID).mo; \
			fi; \
			msgfmt $$po -o crates/linux/unim-gnome-extension/locale/$$lang/LC_MESSAGES/$(UUID).mo; \
		done; \
	fi

pack: gnome-extension
	@rm -f $(ZIP_FILE) && cd crates/linux/unim-gnome-extension && zip -r ../../../$(ZIP_FILE) .

install-gnome-extension: gnome-extension
	@tools/stage-gnome-extension.sh "$(DESTDIR)$(GNOME_EXTENSION_DIR)"
	@# 도는 셸의 적재기에 설치가 끝났음을 알린다(deb postinst·rpm posttrans 와 같은 파일).
	@if [ -z "$(DESTDIR)" ] && [ -w /run ]; then touch /run/unim-gnome-reload; fi
	@echo "✅ GNOME Extension 설치 완료!"
	@if [ -z "$(DESTDIR)" ] && [ -d "$$HOME/.local/share/gnome-shell/extensions/$(UUID)" ]; then \
		echo "⚠️  $$HOME/.local/share/gnome-shell/extensions/$(UUID) 가 있다 — 같은 UUID 의 사용자 사본이" \
		     "시스템 설치본을 가려 새 코드가 로드되지 않는다(make dev-extension 이 만든 사본). 옮기거나 지우고 재로그인할 것."; \
	fi

install-extension: install-gnome-extension
uninstall-extension: uninstall-gnome-extension

uninstall-gnome-extension:
	@rm -rf "$(DESTDIR)$(GNOME_EXTENSION_DIR)"

enable-gnome-extension:
	@gnome-extensions enable $(UUID)

disable-gnome-extension:
	@gnome-extensions disable $(UUID)

log-gnome-extension:
	@journalctl -f -o cat /usr/bin/gnome-shell

# ─── Debian ──────────────────────────────────────────────────────────────────

deb:
	@# dpkg 는 루트의 debian/ 만 본다. 실물은 packaging/debian 이고 링크는 커밋하지 않는다.
	@if [ -d debian ] && [ ! -L debian ]; then echo '❌ 루트에 옛 debian/ 폴더가 남아 있습니다. 안을 확인하고 치운 뒤 다시 실행하세요.'; exit 1; fi
	@ln -sfn packaging/debian debian
	@dpkg-buildpackage -us -uc -b -jauto
	@mkdir -p $(DEB_DIR)
	@mv -f ../*.deb ../*.ddeb ../unim*.changes ../unim*.buildinfo $(DEB_DIR)/ 2>/dev/null || true
	@echo "✅ Debian packages: $(DEB_DIR)/" && ls -la $(DEB_DIR)/

clean-deb:
	@if [ -L debian ]; then rm -f debian; fi
	@rm -rf $(DEB_DIR)
	@rm -f ../*.deb ../*.ddeb ../unim*.changes ../unim*.buildinfo ../unim*.tar.gz ../unim*.dsc

# ─── RPM ─────────────────────────────────────────────────────────────────────

RPM_VERSION := $(shell grep '^version' Cargo.toml | head -1 | sed 's/.*"\(.*\)".*/\1/')
RPM_TOPDIR  := $(CURDIR)/packaging/rpm/build

rpm: _check-build
	@echo "  → Preparing RPM source tarball..."
	@mkdir -p $(RPM_TOPDIR)/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS}
	@git archive --format=tar.gz --prefix=unim-$(RPM_VERSION)/ HEAD \
	    -o $(RPM_TOPDIR)/SOURCES/unim-$(RPM_VERSION).tar.gz
	@cp packaging/rpm/unim.spec $(RPM_TOPDIR)/SPECS/unim.spec
	@echo "  → Running rpmbuild..."
	@rpmbuild --define "_topdir $(RPM_TOPDIR)" -ba $(RPM_TOPDIR)/SPECS/unim.spec
	@echo "✅ RPM packages: $(RPM_TOPDIR)/RPMS/" && find $(RPM_TOPDIR)/RPMS -name '*.rpm' | sort

clean-rpm:
	@rm -rf $(RPM_TOPDIR)
	@echo "✅ RPM build directory cleaned"

# ─── Windows (native / cross-compile + MSI 가이드) ───────────────────────────
# 정도(正道) 빌드 경로:
#   1) 실제 배포용 MSI 는 GitHub Actions (windows-2022 + MSVC + WiX 3.x) 산출물.
#      Workflow:  .github/workflows/windows-msi.yml
#      Artifact:  unim-<version>-x64-msi
#   2) 로컬 (Linux 호스트) 타깃은 sanity check 전용 — cargo check / cargo build
#      로 cross-compile 가능 여부만 검증한다. Linux 산출물은 MSI 로 패키징하지
#      말 것. mingw GNU ABI 의 windows-rs COM vtable 정합성을 보장할 수 없다.
#
# Sanity 사전 준비 (Linux cross-compile):
#   rustup target add x86_64-pc-windows-gnu       # mingw (sanity 권장)
#   sudo apt install mingw-w64                    # gnu 타겟용 linker
#   # 또는
#   rustup target add x86_64-pc-windows-msvc      # msvc (lld 필요, sanity 한정)

# WIN_CRATES — 로컬(Linux 호스트) sanity 검증 대상 크레이트.
#
# unim-settings 는 일부러 제외한다: Slint 를 renderer-skia 로 고정(crates/apps/unim-settings/Cargo.toml)
# 했고 skia-bindings 는 Windows 타깃 빌드에 MSVC 툴체인을 요구해서, mingw GNU cross 로는
# 구조적으로 빌드되지 않는다(로컬 실측 확인 — 억지 우회 금지).
# 대신 CI 가 MSVC 러너에서 검증한다:
#   .github/workflows/windows-msi.yml
#     · "cargo check (Windows crates, MSVC target)" → -p unim-settings 포함
#     · "cargo build (dist, MSI payloads)"       → unim-settings.exe 산출
#   PR 에서는 돌지 않는다. 릴리스 직전이나 설정앱을 크게 고쳤을 때 손으로 돌린다.
# ⇒ `make check-windows` 통과는 "설정앱까지 검증됨" 을 뜻하지 않는다.
# unim-popup-win(후보 팝업·토스트 렌더러, 순수 Win32/GDI — mingw GNU 로 빌드된다)도 포함한다:
# NOTIFY P4 토스트 창이 여기에 생겨 리눅스에서 컴파일 회귀를 잡아야 한다.
# unim-cli·unim-dbus 도 포함한다. CLI 는 cfg 게이트 없이 플랫폼 중립이고 config
# 경로도 코어가 %APPDATA% 로 분기하므로, Windows 에서 변환·config 서브커맨드가
# 그대로 동작한다(trigger·daemon 은 데몬이 없어 런타임 미지원). 여기에 넣어 두면
# 리눅스 전용 API 가 새로 섞여 들어올 때 즉시 잡힌다.
WIN_CRATES := -p unim -p unim-env -p unim-hangul -p unim-capi -p unim-tsf -p unim-charhook -p unim-imm32 -p unim-dbus -p unim-cli -p unim-popup-win

ifeq ($(OS),Windows_NT)
    WIN_NATIVE  := 1
    WIN_TARGET  ?=
else
    WIN_NATIVE  :=
    WIN_TARGET  ?= $(shell rustup target list --installed 2>/dev/null | \
                          grep -E '^x86_64-pc-windows-(gnu|msvc)$$' | head -1)
endif

WIN_CARGO_FLAGS := $(if $(WIN_TARGET),--target $(WIN_TARGET))
WIN_OUT_DIR     := target/$(if $(WIN_TARGET),$(WIN_TARGET)/,)release

# 네이티브/크로스 환경 검증 (mingw 타겟이면 mingw-w64 toolchain 필수)
define _check_windows_env
	@if [ -z "$(WIN_NATIVE)" ] && [ -z "$(WIN_TARGET)" ]; then \
		echo "❌ Windows target 미설치."; \
		echo "   rustup target add x86_64-pc-windows-gnu   (권장: mingw)"; \
		echo "   rustup target add x86_64-pc-windows-msvc  (대안: lld 필요)"; \
		exit 1; \
	fi
	@if [ "$(WIN_TARGET)" = "x86_64-pc-windows-gnu" ] && \
	    ! command -v x86_64-w64-mingw32-gcc >/dev/null 2>&1; then \
		echo "❌ mingw-w64 toolchain 누락. sudo apt install mingw-w64"; \
		exit 1; \
	fi
endef

check-windows:
	@echo "🔍 Windows 컴파일 검증 ($(if $(WIN_NATIVE),native,$(if $(WIN_TARGET),cross: $(WIN_TARGET),no-target)))..."
	$(_check_windows_env)
	@$(CARGO) check $(WIN_CARGO_FLAGS) $(WIN_CRATES)
	@echo "✅ Windows check 통과 (sanity: $(WIN_CRATES))"
	@echo "ℹ️  unim-settings(Slint/skia)는 로컬 cross 검증 불가 — MSVC CI(windows-msi.yml)가 담당."

build-windows:
	@echo "🔨 Windows sanity 빌드 ($(if $(WIN_NATIVE),native,$(if $(WIN_TARGET),cross: $(WIN_TARGET),no-target)))..."
	@if [ -z "$(WIN_NATIVE)" ]; then \
		echo "⚠️  로컬 (Linux) 빌드는 sanity 전용. 배포용 MSI 는 GitHub Actions windows-msi.yml 에서만 빌드한다."; \
		echo "ℹ️  unim-settings 는 이 목록에 없다 — MSVC CI 가 빌드·검증한다."; \
	fi
	$(_check_windows_env)
	@$(CARGO) build --release $(WIN_CARGO_FLAGS) $(WIN_CRATES)
	@echo "✅ Windows 빌드 완료: $(WIN_OUT_DIR)/"
	@ls -1 $(WIN_OUT_DIR)/*.{exe,dll} 2>/dev/null | sed 's|^|   |' || true

clean-windows:
	@rm -rf target/x86_64-pc-windows-gnu target/x86_64-pc-windows-msvc
	@rm -rf dist
	@echo "✅ Windows target 디렉토리 정리 완료"

# globals.rs → packaging/windows/wix/generated/guids.wxi 단일 진실원 동기화
wxi-guids:
	@bash packaging/windows/wix/gen-guids.sh

# wxi 가 globals.rs 와 동기화돼 있는지 검사 (CI 와 동일)
check-wxi-guids:
	@bash packaging/windows/wix/gen-guids.sh >/dev/null
	@if ! git diff --exit-code packaging/windows/wix/generated/guids.wxi >/dev/null 2>&1; then \
		echo "❌ packaging/windows/wix/generated/guids.wxi 가 crates/windows/unim-tsf/src/globals.rs 와 어긋남."; \
		echo "   make wxi-guids 실행 후 커밋."; \
		exit 1; \
	fi
	@echo "✅ wxi GUID/version 동기화"

msi:
	@echo "ℹ️  배포용 MSI 는 GitHub Actions (.github/workflows/windows-msi.yml) 에서 빌드."
	@echo "   - 로컬 Linux 호스트의 wixl 빌드는 폐기되었다 (P0: 토큰 치환 미흡, mingw ABI 불일치)."
	@echo "   - workflow_dispatch(수동)로 실행 → Artifact 'unim-<version>-x64-msi' 다운로드."
	@echo "   - 로컬 sanity 만 필요하면: make wxi-guids && make check-windows"
	@exit 0

# ─── Test & Verification ─────────────────────────────────────────────────────

# GNOME 확장은 컴파일 검사를 받지 않는다 — 셸이 API 를 하나 없애면 빌드도
# 테스트도 다 통과한 채 사용자 기계에서만 터진다. 아래 둘이 그 구멍을 막는다.
# 어느 쪽도 로그아웃을 요구하지 않으므로 개발 중에 부담 없이 돌릴 수 있다.

# 정적 — 확장이 쓰는 GI 심볼이 이 기계의 GNOME 에 실재하는지 대조.
check-gnome-api:
	@tools/check-gnome-api.sh

# 논리 — gi 의존 없는 확장 순수 모듈(pointer_hints.js: 대상③ 거부 신호용 포인터 분류)을 node 로
# 단위 시험하고, 확장 소스 정적 검사(클립보드·PRIMARY 읽기 금지, 힌트·능력 배선)를 함께 돌린다.
# GNOME·gjs 없이 돌고, node 가 없는 기계에서는 건너뛴다.
test-gnome-logic:
	@if command -v node >/dev/null 2>&1; then \
		node tools/test-gnome-surrounding-hints.mjs; \
	else \
		echo "⏭️  node 가 없어 확장 순수 로직 시험을 건너뛴다."; \
	fi

# 논리(C) — GTK 프런트 공용 순수 모듈(unim_surrounding_word.c: 대상③ 교체 전 expect 대조)을
# 단위 시험한다. 데몬·시험 앱을 띄우지 않는다. glib-2.0 개발 파일이 없으면 건너뛴다.
test-gtk-logic:
	@if pkg-config --exists glib-2.0 2>/dev/null; then \
		mkdir -p build && \
		$(CC) -Wall -Wextra -Icrates/unim-frontends/gtk-common/include $$(pkg-config --cflags glib-2.0) \
			crates/linux/unim-frontends/gtk-common/src/unim_surrounding_word.c \
			tools/tests/unit-c/test_surrounding_word.c \
			$$(pkg-config --libs glib-2.0) -o build/test_surrounding_word && \
		build/test_surrounding_word; \
	else \
		echo "⏭️  glib-2.0 개발 파일이 없어 GTK 순수 로직 시험을 건너뛴다."; \
	fi

# 동적 — headless 셸에 실제로 올려 활성화가 끝까지 가는지 로그로 확인.
# enable() 이 중간에 죽어도 GNOME 은 확장을 '사용 중' 으로 표시하기 때문에
# 정적 검사만으로는 "켜졌는데 안 되는" 상태를 못 가려낸다.
smoke-gnome-extension:
	@tools/smoke-gnome-extension.sh

# 이 기계의 데스크톱 환경에서 확장이 살아 있는지 한 번에 본다.
# GNOME 이 없는 기계에서는 두 스크립트가 스스로 건너뛰므로 그냥 통과한다.
check-compat: check-gnome-api test-gnome-logic smoke-gnome-extension
	@echo "✅ 이 기계의 GNOME 에서 확장 호환성 확인 완료."

# ── 정적 분석·공급망 게이트 (CI linux-ci.yml·windows-msi.yml 과 같은 기준) ──
# clippy: 경고 0 이 기준이다. CI 는 RUSTFLAGS=-Dwarnings 로 막는다.
clippy:
	cargo clippy --workspace --all-targets --locked -- -D warnings

# Windows 전용 코드(cfg(windows))를 Linux 에서 린트한다. 링크하지 않으므로 MSVC 없이 된다.
# 준비: rustup target add x86_64-pc-windows-msvc. ring 을 빌드하는 크레이트(설정·음성 등)는 빠진다.
clippy-windows:
	cargo clippy --target x86_64-pc-windows-msvc --all-targets --locked \
		-p unim -p unim-env -p unim-hangul -p unim-capi -p unim-tsf -p unim-charhook -p unim-imm32 -p unim-windows-common -p unim-popup-win \
		-- -D warnings

# 보안 권고(RustSec)·라이선스·출처 검사. 설정은 tools/deny.toml. 준비: cargo install cargo-deny --locked
deny:
	cargo deny --workspace --config tools/deny.toml check


test:
	@echo "UNIM 설치 상태 확인"
	@for f in $(REAL_LIBDIR)/libunim_capi.so \
	          $(GTK3_IMMODULE_DIR)/im-unim.so $(GTK4_IMMODULE_DIR)/libim-unim.so \
	          $(QT5_PLUGIN_DIR)/libunim.so $(QT6_PLUGIN_DIR)/libunim.so; do \
		printf "  %-55s %s\n" "$$f" "$$([ -f $(DESTDIR)$$f ] && echo '✓' || echo '✗')"; \
	done
	@for cmd in unim-cli unim-indicator unim-settings unim-popup-service; do \
		printf "  %-55s %s\n" "$(BINDIR)/$$cmd" "$$([ -f $(DESTDIR)$(BINDIR)/$$cmd ] && echo '✓' || echo '✗')"; \
	done
	@for cmd in unim-daemon unim-xim unim-wayland; do \
		printf "  %-55s %s\n" "$(LIBEXECDIR)/$$cmd" "$$([ -f $(DESTDIR)$(LIBEXECDIR)/$$cmd ] && echo '✓' || echo '✗')"; \
	done

# CMake-based test apps (static pattern rule) — 빌드 후 바로 실행
# 띄울 IM 경로를 앱마다 못박는다 — 세션 값(GNOME Wayland 는 GTK_IM_MODULE=wayland)을
# 물려받으면 GTK3·GTK4 앱이 UNIM 네이티브 모듈이 아니라 text-input-v3 → GNOME 확장 경로로 붙는다.
#   gtk3·gtk4 : GTK_IM_MODULE=unim (네이티브 IM 모듈)
#   gnome     : GTK_IM_MODULE 비움 (GNOME Shell IME 경로 — GTK4 앱을 쓴다)
#   xim       : 세션 XMODIFIERS 그대로
TEST_APP_ENV_gtk3  := GTK_IM_MODULE=unim
TEST_APP_ENV_gtk4  := GTK_IM_MODULE=unim
TEST_APP_ENV_gnome := -u GTK_IM_MODULE
TEST_APP_ENV_wayland := GTK_IM_MODULE=wayland GDK_BACKEND=wayland
TEST_APP_ENV_xim   :=

#   wayland   : GTK4 앱을 text-input-v3 로 붙인다
# GNOME 확장·Wayland 경로는 GTK4 앱을 그대로 쓴다(앱은 같고 환경만 다르다).
test-gnome test-wayland: test-%:
	$(call cmake_build,tools/tests/unim-test-gtk4,gtk4 test app)
	@echo "🚀 Launching unim-test-gtk4 ($(TEST_APP_ENV_$*)) ..."
	@env $(TEST_APP_ENV_$*) ./tools/tests/unim-test-gtk4/build/unim-test-gtk4 &

test-gtk3 test-gtk4 test-xim: test-%:
	$(call cmake_build,tools/tests/unim-test-$*,$* test app)
	@echo "🚀 Launching unim-test-$* ($(or $(TEST_APP_ENV_$*),세션 환경 그대로)) ..."
	@env $(TEST_APP_ENV_$*) ./tools/tests/unim-test-$*/build/unim-test-$* &

# Qt5·Qt6 는 소스 한 벌(tools/tests/unim-test-qt)에서 바이너리 두 개가 나온다.
# 디렉토리 이름과 바이너리 이름이 다르므로 위 패턴에 넣을 수 없다.
test-qt5 test-qt6: test-%:
	$(call cmake_build,tools/tests/unim-test-qt,Qt5/Qt6 test app)
	@echo "🚀 Launching unim-test-$* ..."
	@# Qt 6.8+ 는 QT_IM_MODULES(목록)를 QT_IM_MODULE 보다 먼저 본다 — 세션의 "wayland;unim" 이면
	@# Qt6 가 text-input(GNOME 확장)으로 가므로 둘 다 unim 으로 덮는다. Qt5 는 QT_IM_MODULES 를 모른다.
	@env QT_IM_MODULE=unim QT_IM_MODULES=unim ./tools/tests/unim-test-qt/build/unim-test-$* &

test-dbus: build-rust
	@./$(OUT)/unim-daemon -n &
	@sleep 2
	@busctl --user list 2>/dev/null | grep -i unim || echo "⚠️  unim 서비스 없음"
	@busctl --user introspect org.atit.unim.InputMethod /org/atit/unim/InputMethod 2>/dev/null | head -15 || true
	@pkill -f "unim-daemon" 2>/dev/null || true

build-tests: build-frontends
	$(call cmake_build,tools/tests/unim-test-gtk3,GTK3 Test App)
	$(call cmake_build,tools/tests/unim-test-gtk4,GTK4 Test App)
	$(call cmake_build,tools/tests/unim-test-qt,Qt5/Qt6 Test App)
	$(call cmake_build,tools/tests/unim-test-xim,XIM Test App)
	@echo "✅ 모든 테스트 앱 빌드 완료!"

# ─── 테스트 앱 자동시험 (XTEST 로 실제 키를 넣는다) ─────────────────────────
#
# 판정 기준은 앱이 남긴 `field.render` — 화면에 실제로 나타나는 문자열이다.
# 데몬 스모크(`smoke-test`)와 달리 툴킷·IM 모듈 경로를 전부 탄다.
# 설계: docs/dev/testing/TEST_APPS.md

test-apps: build-tests
	@./tools/tests/harness/run.py --all

test-app: build-tests
	@./tools/tests/harness/run.py --app $(APP)

test-apps-list:
	@./tools/tests/harness/run.py --list

# ─── 기능 타이핑(L3) — Xvfb 격리 시험 ─────────────────────────────────────────
#
# tools/ci/functional-test.sh 를 로컬에서 target/release 빌드본으로 돌린다.
# CI 매트릭스 레그(tools/ci/build-{deb,rpm}.sh --smoke)는 같은 스크립트를
# *설치된 패키지*(/usr/libexec/unim-daemon 등 기본 경로)에 대해 돌린다 — 여기는
# UNIM_DAEMON_BIN/UNIM_XIM_BIN 으로 target/release 를 가리켜 그 대체 경로다.
#
# ⚠️ 격리 설계: 스크립트가 HOME/XDG_*/UNIM_*_DIR 전부를 자체 스크래치 디렉터리로
# 바꾸고 Xvfb 를 별도 :99 에 새로 띄운 뒤 그 안에서만 데몬을 기동한다 — 실행 중인
# 실세션 unim 데몬·~/.config/unim·실 세션 D-Bus 버스는 건드리지 않는다(닿을 방법이
# 없다: dbus-run-session 이 매번 새 세션 버스를 만든다). 그래도 로그인 중인
# 그래픽 세션에서 실행하면 Xvfb·xdotool·데몬 프로세스가 잠깐 떠 있는 동안 CPU를
# 나눠 쓴다 — CI 컨테이너 전용으로 두고 이 기계(호스트)에서는 실행하지 않는다.
check-runtime-x11:
	@echo "🚫 이 타깃은 문서화 전용이다 — 호스트 실세션 보호를 위해 자동 실행하지 않는다."
	@echo "   CI 컨테이너 등 격리된 환경에서 직접 돌리려면:"
	@echo "   UNIM_DAEMON_BIN=$(CURDIR)/target/release/unim-daemon \\"
	@echo "   UNIM_XIM_BIN=$(CURDIR)/target/release/unim-xim \\"
	@echo "   tools/ci/functional-test.sh local"

# ─── Sandbox (Xephyr) ────────────────────────────────────────────────────────

sandbox: build-tests
	@./tools/sandbox.sh $(SANDBOX_APP)

sandbox-gtk3 sandbox-gtk4 sandbox-qt5 sandbox-qt6 sandbox-xim: sandbox-%: build-tests
	@./tools/sandbox.sh $*

sandbox-indicator: build-tests
	@./tools/sandbox.sh --indicator

# ─── Clean ───────────────────────────────────────────────────────────────────

clean:
	@rm -f $(ZIP_FILE)
	@rm -rf target/lib
	@rm -rf crates/linux/unim-gnome-extension/icons crates/linux/unim-gnome-extension/locale
	@rm -f crates/linux/unim-gnome-extension/schemas/gschemas.compiled
	@rm -rf crates/linux/unim-frontends/gtk3/build crates/linux/unim-frontends/gtk4/build \
	        crates/linux/unim-frontends/qt5/build crates/linux/unim-frontends/qt6/build
	@rm -rf tools/tests/unim-test-gtk3/build tools/tests/unim-test-gtk4/build \
	        tools/tests/unim-test-qt/build \
	        tools/tests/unim-test-xim/build

clean-all: clean clean-deb
	@$(CARGO) clean

# ─── Quick Dev (requires initial: make build && sudo make install PREFIX=/usr)

dev-gtk3:
	@cd crates/linux/unim-frontends/gtk3/build && $(MAKE) --no-print-directory
	@sudo cp crates/linux/unim-frontends/gtk3/build/im-unim.so $(GTK3_IMMODULE_DIR)/
	@echo "✅ GTK3 모듈 배포 완료!"

dev-gtk4:
	@cd crates/linux/unim-frontends/gtk4/build && $(MAKE) --no-print-directory
	@sudo cp crates/linux/unim-frontends/gtk4/build/libim-unim.so $(GTK4_IMMODULE_DIR)/
	@echo "✅ GTK4 모듈 배포 완료!"

dev-qt5:
	@cd crates/linux/unim-frontends/qt5/build && $(MAKE) --no-print-directory
	@sudo cp crates/linux/unim-frontends/qt5/build/libunim.so $(QT5_PLUGIN_DIR)/
	@echo "✅ Qt5 플러그인 배포 완료!"

dev-qt6:
	@cd crates/linux/unim-frontends/qt6/build && $(MAKE) --no-print-directory
	@sudo cp crates/linux/unim-frontends/qt6/build/libunim.so $(QT6_PLUGIN_DIR)/
	@echo "✅ Qt6 플러그인 배포 완료!"

dev-core:
	@$(CARGO) build --release -p unim-capi
	@sudo cp target/release/libunim_capi.so $(REAL_LIBDIR)/
	@echo "✅ 코어 라이브러리 배포 완료!"

# dev-* 타겟은 실제 설치된 경로를 자동 감지하여 배포
# (make install PREFIX=/usr 로 설치했으면 /usr/libexec, 아니면 /usr/local/libexec)
DEV_DAEMON_PATH := $(shell command -v unim-daemon 2>/dev/null || find /usr/libexec /usr/local/libexec -name unim-daemon -print -quit 2>/dev/null)
DEV_LIBEXECDIR  := $(if $(DEV_DAEMON_PATH),$(dir $(DEV_DAEMON_PATH)),$(LIBEXECDIR)/)
DEV_BINDIR      := $(shell dirname $$(command -v unim-cli 2>/dev/null || echo $(BINDIR)/unim-cli))

dev-daemon:
	@$(CARGO) build --release -p unim-daemon
	@pkill -9 -x unim-daemon 2>/dev/null || true
	@sleep 0.5
	@sudo cp target/release/unim-daemon $(DEV_LIBEXECDIR)
	@UNIM_DEVELOP=1 $(DEV_LIBEXECDIR)unim-daemon -n --replace &
	@sleep 1
	@echo "✅ 데몬 빌드→중지→설치($(DEV_LIBEXECDIR))→재시작 완료!"

dev-xim:
	@$(CARGO) build --release -p unim-xim
	@pkill -9 -x unim-xim 2>/dev/null || true
	@sleep 0.5
	@sudo cp target/release/unim-xim $(DEV_LIBEXECDIR)
	@echo "✅ XIM 서버 배포 완료!"

dev-wayland:
	@$(CARGO) build --release -p unim-wayland
	@pkill -9 -x unim-wayland 2>/dev/null || true
	@sleep 0.5
	@sudo cp target/release/unim-wayland $(DEV_LIBEXECDIR)
	@echo "✅ Wayland IM 배포 완료!"

dev-indicator:
	@$(CARGO) build --release -p unim-indicator
	@pkill -9 -x unim-indicator 2>/dev/null || true
	@sleep 0.5
	@sudo cp target/release/unim-indicator $(DEV_BINDIR)/
	@echo "✅ unim-indicator 배포 완료!"

dev-settings:
	@$(CARGO) build --release -p unim-settings
	@pkill -9 -f unim-settings 2>/dev/null || true
	@sleep 0.5
	@sudo cp target/release/unim-settings $(DEV_BINDIR)/
	@echo "✅ unim-settings 배포 완료!"

dev-popup-service:
	@$(CARGO) build --release -p unim-popup-service
	@pkill -9 -x unim-popup-service 2>/dev/null || true
	@sleep 0.5
	@sudo cp target/release/unim-popup-service $(DEV_BINDIR)/
	@echo "✅ unim-popup-service 배포 완료!"

dev-keymap-studio:
	@$(CARGO) run -p unim-keymap-studio

dev-typing-practice:
	@$(CARGO) run -p unim-typing-practice

dev-screen-keyboard:
	@$(CARGO) run -p unim-osk

build-keymap-studio:
	@$(CARGO) build --release -p unim-keymap-studio

build-typing-practice:
	@$(CARGO) build --release -p unim-typing-practice

build-screen-keyboard:
	@$(CARGO) build --release -p unim-osk

dev-extension:
	@mkdir -p ~/.local/share/gnome-shell/extensions/$(UUID)/schemas
	@mkdir -p ~/.local/share/gnome-shell/extensions/$(UUID)/icons
	@cp -f crates/linux/unim-gnome-extension/*.js crates/linux/unim-gnome-extension/*.css \
		crates/linux/unim-gnome-extension/metadata.json \
		~/.local/share/gnome-shell/extensions/$(UUID)/
	@cp -f crates/linux/unim-gnome-extension/schemas/*.xml \
		~/.local/share/gnome-shell/extensions/$(UUID)/schemas/ 2>/dev/null || true
	@cp -f packaging/icons/unim-korean.svg packaging/icons/unim-english.svg packaging/icons/unim-disabled.svg \
		~/.local/share/gnome-shell/extensions/$(UUID)/icons/ 2>/dev/null || true
	@glib-compile-schemas ~/.local/share/gnome-shell/extensions/$(UUID)/schemas 2>/dev/null || true
	@echo "✅ Extension 배포 완료! GNOME Shell 재시작 필요 (로그아웃→로그인)."
	@echo "⚠️  이 사본은 같은 UUID 의 시스템 설치본(deb/make install)을 가린다. 개발이 끝나면 지울 것: rm -r ~/.local/share/gnome-shell/extensions/$(UUID)"

dev-extension-hot:
	@tools/dev-extension-reload.sh

dev-restart:
	@pkill -9 -x unim-daemon 2>/dev/null; pkill -9 -x unim-xim 2>/dev/null; \
	 pkill -9 -x unim-wayland 2>/dev/null; pkill -9 -x unim-indicator 2>/dev/null; \
	 pkill -9 -x unim-settings 2>/dev/null; pkill -9 -x unim-popup-service 2>/dev/null; sleep 1
	@UNIM_DEVELOP=1 $(DEV_LIBEXECDIR)unim-daemon -n --replace &
	@sleep 1
	@echo "✅ 모든 UNIM 프로세스 재시작 완료!"

# ─── Test Automation ─────────────────────────────────────────────────────────

log-check:
	@./tools/unim-log-check.sh

log-watch:
	@./tools/unim-log-check.sh --watch

log-clear:
	@./tools/unim-log-check.sh --clear

smoke-test:
	@./tools/dbus-smoke-test.sh

dev-test: build-rust
	@echo ""
	@echo "═══ UNIM Dev Test ═══"
	@echo ""
	@echo "── 1. 로그 초기화 ──"
	@> ~/.unim-errors.log
	@echo "✅ 로그 클리어"
	@echo ""
	@echo "── 2. 데몬 재시작 ──"
	@pkill -f unim-daemon 2>/dev/null || true
	@sleep 1
	@echo "✅ 데몬 종료 (DBus 자동활성화)"
	@echo ""
	@echo "── 3. 유닛 테스트 ──"
	@$(CARGO) test --workspace --quiet
	@echo ""
	@echo "── 4. DBus 스모크 테스트 ──"
	@./tools/dbus-smoke-test.sh
	@echo ""
	@echo "── 5. 로그 체크 ──"
	@./tools/unim-log-check.sh
	@echo ""
	@echo "═══ Dev Test 완료 ═══"
