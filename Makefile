# make                build the Linux Publisher GUI (make linux)
# make install        install Publisher, with its desktop entry, icons and man pages, under PREFIX
# make windows        cross-compile the Windows client
# make windows-pack-installer         build a pack installer from the BRAHMIN_INSTALLER_* values
# make windows-pack-installer-signed  build one and sign it with the BRAHMIN_AUTHENTICODE_* values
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
LINUX_APP := brahmin-admin-gui
WINDOWS_TARGET ?= x86_64-pc-windows-msvc
WINDOWS_CARGO ?= $(CARGO) xwin

LINUX_PACKAGE = -p brahmin-admin

.PHONY: all linux linux-gui linux-admin install deb rpm aur windows windows-client windows-gui windows-pack-installer

all: linux windows

linux: linux-gui

linux-gui:
	$(CARGO) build --locked --release $(LINUX_PACKAGE) --no-default-features --features gui --target-dir "$(TARGET_DIR)/linux-gui" $(CARGO_ARGS)

linux-admin:
	$(CARGO) build --locked --release -p brahmin-admin --target-dir "$(TARGET_DIR)"

install: linux
	$(INSTALL) -d "$(DESTDIR)$(BINDIR)"
	$(INSTALL) -m 0755 "$(TARGET_DIR)/linux-gui/release/brahmin-admin" "$(DESTDIR)$(BINDIR)/brahmin-admin-gui"
	$(INSTALL) -d "$(DESTDIR)$(MANDIR)/man1"
	$(INSTALL) -m 0644 man/brahmin-admin.1 "$(DESTDIR)$(MANDIR)/man1/brahmin-admin.1"
	$(INSTALL) -m 0644 man/brahmin-admin.1 "$(DESTDIR)$(MANDIR)/man1/brahmin-admin-gui.1"
	$(INSTALL) -D -m 0644 "share/applications/$(LINUX_APP).desktop" "$(DESTDIR)$(APPDIR)/$(LINUX_APP).desktop"
	for size in $(ICON_SIZES); do \
		$(INSTALL) -D -m 0644 "share/icons/$(LINUX_APP)-$$size.png" "$(DESTDIR)$(ICONDIR)/$${size}x$${size}/apps/$(LINUX_APP).png" || exit 1; \
	done

windows: windows-client

windows-client: windows-gui

windows-gui:
	$(WINDOWS_CARGO) build --locked --release --target "$(WINDOWS_TARGET)" -p brahmin-client --no-default-features --features gui --target-dir "$(TARGET_DIR)"
	cp "$(TARGET_DIR)/$(WINDOWS_TARGET)/release/brahmin-client.exe" "$(TARGET_DIR)/$(WINDOWS_TARGET)/release/brahmin-client-gui.exe"

windows-pack-installer:
	@test -n "$${BRAHMIN_INSTALLER_PACK_ID}" && test -n "$${BRAHMIN_INSTALLER_PUBLIC_KEY}" && test -n "$${BRAHMIN_INSTALLER_VIEWER_LINK}" || { echo "Use Save Windows installer in Publisher, or set all three installer pack values."; exit 1; }
	$(WINDOWS_CARGO) build --locked --release --target "$(WINDOWS_TARGET)" -p brahmin-client --no-default-features --features gui --target-dir "$(TARGET_DIR)/windows-pack"
	cp "$(TARGET_DIR)/windows-pack/$(WINDOWS_TARGET)/release/brahmin-client.exe" "$(TARGET_DIR)/windows-pack/brahmin-pack-installer.exe"

.PHONY: windows-pack-installer-signed
windows-pack-installer-signed: windows-pack-installer
	sh scripts/sign-pack-installer.sh "$(TARGET_DIR)/windows-pack/brahmin-pack-installer.exe" "$(TARGET_DIR)/windows-pack-signed/brahmin-pack-installer.exe"

deb rpm aur:
	PACKAGE=b-for-brahmin-downloader VERSION="$(VERSION)" RPM_SPEC=packaging/rpm/b-for-brahmin-downloader.spec \
		PKGBUILD=packaging/arch/PKGBUILD FETCH="$(CARGO) fetch --locked" sh packaging/build-package.sh $@
