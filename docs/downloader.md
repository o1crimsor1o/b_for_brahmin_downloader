# Windows and Linux downloader

The downloader reads a Proton Drive Viewer link without an account. It uses
the existing B-for-Brahmin mod library when it finds one. Pass `--mods-dir`
with an existing directory to choose the destination explicitly, or enter
the path in the desktop interface.

## Build and run on Windows

From the repository root on Linux, run `make windows` with stable Rust,
`cargo-xwin`, LLVM, and the `x86_64-pc-windows-msvc` Rust target installed.
Copy `target/x86_64-pc-windows-msvc/release/brahmin-client.exe` to the Windows
machine. On a Windows development host, build it with
`cargo build --locked --release -p brahmin-client --no-default-features --features gui`
using the MSVC toolchain. Open the executable to launch its GUI. Enter the
Viewer link and mods directory, load the catalog, and choose a mod.

From PowerShell in the directory containing the executable:

```powershell
$env:BRAHMIN_SHARE_URL = Read-Host 'Proton Drive Viewer link, including the fragment'
.\brahmin-client.exe --version
.\brahmin-client.exe list
.\brahmin-client.exe download mod-id --mods-dir 'C:\path\to\mods'
```

Set `BRAHMIN_SHARE_PASSWORD` if the Viewer link has a separate password. Use the
complete ID printed by `list` and install any prerequisites shown by the client.
For Proton Drive QA, use the dummy share and a scratch directory. Its fixture
is transfer test data and should stay out of a game installation.

## Build and run on Linux

Run `make linux` for both Linux variants. The client is in
`target/linux-gui/release/` or `target/linux-tui/release/`. Run
`make install` to put the client and admin in `/usr/local/bin` with both
interfaces. The CLI commands are available in either build.

```sh
brahmin-client gui --mods-dir /path/to/mods
brahmin-client tui --mods-dir /path/to/mods
```

In the TUI, set `BRAHMIN_SHARE_URL` before starting, then use the arrow keys
to choose a mod and press Enter to download.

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
