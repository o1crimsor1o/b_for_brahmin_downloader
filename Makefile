.DEFAULT_GOAL := linux

CARGO ?= cargo
TARGET_DIR ?= target
WINDOWS_TARGET ?= x86_64-pc-windows-msvc
WINDOWS_CARGO ?= $(CARGO) xwin
CLIENT_MANIFEST := brahmin-client/Cargo.toml

.PHONY: all linux linux-admin linux-tui linux-gui linux-client windows windows-client client-required

all: linux-admin linux-client windows-client

linux: linux-admin
ifneq ($(wildcard $(CLIENT_MANIFEST)),)
linux: linux-client
else
	@printf '%s\n' 'Linux admin built. Linux client is pending (brahmin-client/Cargo.toml is missing).'
endif

linux-admin:
	$(CARGO) build --locked --release -p brahmin-admin --target-dir "$(TARGET_DIR)"

linux-tui:
	$(CARGO) build --locked --release -p brahmin-admin --no-default-features --features tui --target-dir "$(TARGET_DIR)/linux-tui"

linux-gui:
	$(CARGO) build --locked --release -p brahmin-admin --no-default-features --features gui --target-dir "$(TARGET_DIR)/linux-gui"

linux-client: client-required
	$(CARGO) build --locked --release -p brahmin-client --target-dir "$(TARGET_DIR)"

windows: windows-client

windows-client: client-required
	$(WINDOWS_CARGO) build --locked --release --target "$(WINDOWS_TARGET)" -p brahmin-client --target-dir "$(TARGET_DIR)"

client-required:
	@test -f "$(CLIENT_MANIFEST)" || { printf '%s\n' 'Cannot build the downloader: brahmin-client/Cargo.toml is missing.' >&2; exit 1; }
