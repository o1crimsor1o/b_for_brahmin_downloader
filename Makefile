.DEFAULT_GOAL := linux

CARGO ?= cargo
TARGET_DIR ?= target
WINDOWS_TARGET ?= x86_64-pc-windows-msvc
WINDOWS_CARGO ?= $(CARGO) xwin

.PHONY: all linux linux-admin linux-tui linux-gui linux-client windows windows-client

all: linux-admin linux-client windows-client

linux: linux-admin linux-client

linux-admin:
	$(CARGO) build --locked --release -p brahmin-admin --target-dir "$(TARGET_DIR)"

linux-tui:
	$(CARGO) build --locked --release -p brahmin-admin --no-default-features --features tui --target-dir "$(TARGET_DIR)/linux-tui"

linux-gui:
	$(CARGO) build --locked --release -p brahmin-admin --no-default-features --features gui --target-dir "$(TARGET_DIR)/linux-gui"

linux-client:
	$(CARGO) build --locked --release -p brahmin-client --target-dir "$(TARGET_DIR)"

windows: windows-client

windows-client:
	$(WINDOWS_CARGO) build --locked --release --target "$(WINDOWS_TARGET)" -p brahmin-client --target-dir "$(TARGET_DIR)"
