# Windows and Linux downloader

The downloader reads a Proton Drive Viewer link without an account. It uses
the existing B-for-Brahmin mod library when it finds one. Pass `--mods-dir`
with an existing directory to choose the destination explicitly, or enter
the path in the desktop interface.

## Build and run on Windows

From the repository root on Linux, run `make windows` with stable Rust,
`cargo-xwin`, LLVM, and the `x86_64-pc-windows-msvc` Rust target installed.
The two build outputs are:

- GUI at `target/x86_64-pc-windows-msvc/release/brahmin-client-gui.exe`
- TUI at `target/windows-tui/x86_64-pc-windows-msvc/release/brahmin-client-tui.exe`

Open either executable and use [Settings](#settings-and-error-log) to
enter the Viewer link and mods directory. On a Windows development host, build the desired
interface with `cargo build --locked --release -p brahmin-client --no-default-features
--features gui` or use `--features tui` with the MSVC toolchain.

From PowerShell in the directory containing the executable:

```powershell
$env:BRAHMIN_SHARE_URL = Read-Host 'Proton Drive Viewer link, including the fragment'
.\brahmin-client-tui.exe --mods-dir 'C:\path\to\mods'
.\brahmin-client-tui.exe --version
.\brahmin-client-tui.exe list
.\brahmin-client-tui.exe download mod-id --mods-dir 'C:\path\to\mods'
```

Set `BRAHMIN_SHARE_PASSWORD` if the Viewer link has a separate password. Use the
complete ID printed by `list` and install any prerequisites shown by the client.
For Proton Drive QA, use the dummy share and a scratch directory. Its fixture
is transfer test data and should stay out of a game installation.

## Build and run on Linux

Run `make linux` for both Linux variants. The client is in
`target/linux-gui/release/` or `target/linux-tui/release/`. Run
`make install` for separately named GUI and TUI binaries in `/usr/local/bin`.
The CLI commands are available in either build.

```sh
brahmin-client-gui
brahmin-client-tui
```

In the TUI, use the arrow keys to choose a mod and press **Enter** to
download. Press **R** to load or reload the catalog.

## Settings and Error log

Open **Help** in the GUI or press **H** from the TUI catalog for a walkthrough
of connecting to the share, choosing a mods directory, and downloading.

Open **Settings** in the GUI or press **S** in the TUI. Paste the full
folder Viewer link supplied by the publisher, including the part after
`#`. Fill in **Share password** only if the publisher supplied a separate
password. Choose an existing **Mods directory**, or leave it blank to browse
the catalog. Applying the settings loads the catalog. In the TUI, use **Tab**
or the arrow keys to change fields, **Ctrl+U** to clear a field, **Enter** to
apply, or **Esc** to cancel.

If the TUI starts without a Viewer link, it opens Settings with **Viewer
link** already selected. Use your terminal's Paste command in that field.

Settings apply for the current session. To prefill them at startup, use
`BRAHMIN_SHARE_URL`, `BRAHMIN_SHARE_PASSWORD` and `--mods-dir` as needed.
Open **Error log** in the GUI or press **L** in the TUI for the last 30
errors and their causes. The log is held in memory, with the configured
Viewer link, token, fragment, and separate password redacted.

## Status and About

The full-width bottom bar shows catalog and download activity, completion
messages, and errors beneath two walking Brahmins. Open **About** in the
GUI or press **V** in the TUI to see the app version, platform, resident
memory, mods directory, catalog timestamp, and available mod count. Return
with **Catalog** in the GUI or **V** or **Esc** in the TUI.

## Download behavior

The downloader validates the public manifest and checks free space on the
destination drive before downloading. It stages the selected bundle inside
`.staging/`, verifies the declared size and SHA-256 of each file, and starts
installation once every required file has verified. Files marked
`install_if_missing` keep their existing local copies. Each verified file is
committed separately, so an I/O failure during installation can leave the
bundle partly installed. Rerun the command after clearing the error.

The GUI and TUI cover catalog browsing and single-bundle downloads. The
Tauri desktop workflow, application downloads, persistent queue, and
self-update are still planned. The Windows executable is the downloader only.
