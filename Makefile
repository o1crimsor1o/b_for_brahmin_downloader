# make                build the Linux GUI and TUI variants (make linux)
# make install        install them, with their desktop entries, icons and man pages, under PREFIX
# make windows        cross-compile the Windows client
# make deb / rpm / aur  build a Debian, Fedora or Arch package of the committed HEAD into dist/
.DEFAULT_GOAL := linux

CARGO ?= cargo
TARGET_DIR ?= target
PREFIX ?= /usr/local
BINDIR ?= $(PREFIX)/bin
MANDIR ?= $(PREFIX)/share/man
DATADIR ?= $(PREFIX)/share
APPDIR ?= $(DATADIR)/applications
ICONDIR ?= $(DATADIR)/icons/hicolor
DESTDIR ?=
INSTALL ?= install
# Extra cargo arguments, e.g. CARGO_ARGS=--frozen for the offline package builds.
CARGO_ARGS ?=
VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
ICON_SIZES := 32 48 64 128 256 512
GUI_APPS := brahmin-client-gui brahmin-admin-gui
WINDOWS_TARGET ?= x86_64-pc-windows-msvc
WINDOWS_CARGO ?= $(CARGO) xwin

LINUX_PACKAGES = -p brahmin-admin -p brahmin-client

.PHONY: all linux linux-tui linux-gui linux-admin linux-client install deb rpm aur windows windows-client windows-gui windows-tui windows-pack-installer

all: linux windows

linux: linux-tui linux-gui

linux-tui:
	$(CARGO) build --locked --release $(LINUX_PACKAGES) --no-default-features --features tui --target-dir "$(TARGET_DIR)/linux-tui" $(CARGO_ARGS)

linux-gui:
	$(CARGO) build --locked --release $(LINUX_PACKAGES) --no-default-features --features gui --target-dir "$(TARGET_DIR)/linux-gui" $(CARGO_ARGS)

.PHONY: linux-pack-installer
linux-pack-installer: linux-gui
	cp "$(TARGET_DIR)/linux-gui/release/brahmin-client" "$(TARGET_DIR)/linux-gui/release/brahmin-pack-installer"

linux-admin:
	$(CARGO) build --locked --release -p brahmin-admin --target-dir "$(TARGET_DIR)"

linux-client:
	$(CARGO) build --locked --release -p brahmin-client --target-dir "$(TARGET_DIR)"

install: linux
	$(INSTALL) -d "$(DESTDIR)$(BINDIR)"
	$(INSTALL) -m 0755 "$(TARGET_DIR)/linux-gui/release/brahmin-admin" "$(DESTDIR)$(BINDIR)/brahmin-admin-gui"
	$(INSTALL) -m 0755 "$(TARGET_DIR)/linux-tui/release/brahmin-admin" "$(DESTDIR)$(BINDIR)/brahmin-admin-tui"
	$(INSTALL) -m 0755 "$(TARGET_DIR)/linux-gui/release/brahmin-client" "$(DESTDIR)$(BINDIR)/brahmin-client-gui"
	$(INSTALL) -m 0755 "$(TARGET_DIR)/linux-tui/release/brahmin-client" "$(DESTDIR)$(BINDIR)/brahmin-client-tui"
	$(INSTALL) -d "$(DESTDIR)$(MANDIR)/man1"
	$(INSTALL) -m 0644 man/brahmin-admin.1 "$(DESTDIR)$(MANDIR)/man1/brahmin-admin.1"
	$(INSTALL) -m 0644 man/brahmin-admin.1 "$(DESTDIR)$(MANDIR)/man1/brahmin-admin-gui.1"
	$(INSTALL) -m 0644 man/brahmin-admin.1 "$(DESTDIR)$(MANDIR)/man1/brahmin-admin-tui.1"
	$(INSTALL) -m 0644 man/brahmin-client.1 "$(DESTDIR)$(MANDIR)/man1/brahmin-client.1"
	$(INSTALL) -m 0644 man/brahmin-client.1 "$(DESTDIR)$(MANDIR)/man1/brahmin-client-gui.1"
	$(INSTALL) -m 0644 man/brahmin-client.1 "$(DESTDIR)$(MANDIR)/man1/brahmin-client-tui.1"
	for app in $(GUI_APPS); do \
		$(INSTALL) -D -m 0644 "share/applications/$$app.desktop" "$(DESTDIR)$(APPDIR)/$$app.desktop" || exit 1; \
		for size in $(ICON_SIZES); do \
			$(INSTALL) -D -m 0644 "share/icons/$$app-$$size.png" "$(DESTDIR)$(ICONDIR)/$${size}x$${size}/apps/$$app.png" || exit 1; \
		done; \
	done

windows: windows-client

windows-client: windows-gui windows-tui

windows-gui:
	$(WINDOWS_CARGO) build --locked --release --target "$(WINDOWS_TARGET)" -p brahmin-client --no-default-features --features gui --target-dir "$(TARGET_DIR)"
	cp "$(TARGET_DIR)/$(WINDOWS_TARGET)/release/brahmin-client.exe" "$(TARGET_DIR)/$(WINDOWS_TARGET)/release/brahmin-client-gui.exe"

windows-tui:
	$(WINDOWS_CARGO) build --locked --release --target "$(WINDOWS_TARGET)" -p brahmin-client --no-default-features --features tui --target-dir "$(TARGET_DIR)/windows-tui"
	cp "$(TARGET_DIR)/windows-tui/$(WINDOWS_TARGET)/release/brahmin-client.exe" "$(TARGET_DIR)/windows-tui/$(WINDOWS_TARGET)/release/brahmin-client-tui.exe"

windows-pack-installer:
	@if [ -n "$${BRAHMIN_INSTALLER_PACK_ID}$${BRAHMIN_INSTALLER_PUBLIC_KEY}$${BRAHMIN_INSTALLER_VIEWER_LINK}" ]; then \
		 test -n "$${BRAHMIN_INSTALLER_PACK_ID}" && test -n "$${BRAHMIN_INSTALLER_PUBLIC_KEY}" && test -n "$${BRAHMIN_INSTALLER_VIEWER_LINK}" || { echo "Set all three installer pack setup values."; exit 1; }; \
	fi
	$(WINDOWS_CARGO) build --locked --release --target "$(WINDOWS_TARGET)" -p brahmin-client --no-default-features --features gui --target-dir "$(TARGET_DIR)/windows-pack"
	cp "$(TARGET_DIR)/windows-pack/$(WINDOWS_TARGET)/release/brahmin-client.exe" "$(TARGET_DIR)/windows-pack/$(WINDOWS_TARGET)/release/brahmin-pack-installer.exe"

.PHONY: windows-pack-installer-signed
windows-pack-installer-signed: windows-pack-installer
	sh scripts/sign-pack-installer.sh "$(TARGET_DIR)/windows-pack/$(WINDOWS_TARGET)/release/brahmin-pack-installer.exe" "$(TARGET_DIR)/windows-pack-signed/brahmin-pack-installer.exe"

deb rpm aur:
	PACKAGE=b-for-brahmin-downloader VERSION="$(VERSION)" RPM_SPEC=packaging/rpm/b-for-brahmin-downloader.spec \
		PKGBUILD=packaging/arch/PKGBUILD FETCH="$(CARGO) fetch --locked" sh packaging/build-package.sh $@
