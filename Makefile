.DEFAULT_GOAL := linux

CARGO ?= cargo
TARGET_DIR ?= target
PREFIX ?= /usr/local
BINDIR ?= $(PREFIX)/bin
DESTDIR ?=
INSTALL ?= install
WINDOWS_TARGET ?= x86_64-pc-windows-msvc
WINDOWS_CARGO ?= $(CARGO) xwin

LINUX_PACKAGES = -p brahmin-admin -p brahmin-client

.PHONY: all linux linux-tui linux-gui linux-admin linux-client install windows windows-client

all: linux windows

linux: linux-tui linux-gui

linux-tui:
	$(CARGO) build --locked --release $(LINUX_PACKAGES) --no-default-features --features tui --target-dir "$(TARGET_DIR)/linux-tui"

linux-gui:
	$(CARGO) build --locked --release $(LINUX_PACKAGES) --no-default-features --features gui --target-dir "$(TARGET_DIR)/linux-gui"

linux-admin:
	$(CARGO) build --locked --release -p brahmin-admin --target-dir "$(TARGET_DIR)"

linux-client:
	$(CARGO) build --locked --release -p brahmin-client --target-dir "$(TARGET_DIR)"

install: linux-admin linux-client
	$(INSTALL) -d "$(DESTDIR)$(BINDIR)"
	$(INSTALL) -m 0755 "$(TARGET_DIR)/release/brahmin-admin" "$(TARGET_DIR)/release/brahmin-client" "$(DESTDIR)$(BINDIR)"

windows: windows-client

windows-client:
	$(WINDOWS_CARGO) build --locked --release --target "$(WINDOWS_TARGET)" -p brahmin-client --no-default-features --features gui --target-dir "$(TARGET_DIR)"
