# Windows and Linux downloader

The downloader reads a Proton Drive Viewer link without an account. It uses
the existing B-for-Brahmin mod library when it finds one. Pass `--mods-dir`
with an existing directory to choose the destination explicitly, or enter
the path in the desktop interface.

## Presets and catalog refresh

Choose a preset above the mod catalog. In the TUI, use **Left** and
**Right** to change presets and **Up** and **Down** to select a mod.
Preset names, membership, and mod order come from the published catalog.

Choose **Refresh catalog** in the GUI or press **R** in the TUI to fetch
the latest published manifest. The status reports whether the catalog
updated or was already current. The downloader keeps your active preset
and selected mod when they remain available, and keeps displaying the
last loaded catalog if a refresh fails.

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

In the TUI, use **Left** and **Right** for presets and **Up** and **Down**
for mods. Press **Enter** to download the selected mod.

## Settings and Error log

Desktop Settings fields use larger text and give long links and paths room
to expand with the window.

Open **Help** in the GUI or press **H** from the TUI catalog for a walkthrough
of connecting to the share, browsing presets, refreshing the catalog, and
downloading.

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

The panel below the mod list shows current activity and errors
as they happen. The latest error appears first, including its cause. Scroll
the panel with the mouse in the GUI or **Page Up** and **Page Down** in the
TUI. **Error log** (**L** in the TUI) opens a larger view of the same history.
The animated bottom bar shows the current catalog or download status, including
completion messages. Open **About** in the
GUI or press **V** in the TUI to see the app version, build target, profile,
Rust compiler, Git revision and date, resident memory, mods directory,
catalog timestamp, and available mod count. Use the arrow keys to scroll in
the TUI. Return
with **Catalog** in the GUI or **V** or **Esc** in the TUI.

## Download behavior

Selecting a mod shows its file count and Nexus Mods URL when provided.
Download installs the files attached to that mod in the public catalog.
Presets group mod records for browsing.

The downloader validates the public manifest and checks free space on the
destination drive before downloading. It verifies the declared size and
SHA-256 of each file and starts installation once every required file has
verified. Files marked `install_if_missing` keep their existing local copies.
Installed files that already match the catalog are skipped and reported as
up to date.

### Updates and uninstalling

The downloader records each mod it installs in `.staging/installed_mods.json`:
the version and every file's name, SHA-256, and size. The catalog marks those
mods **Installed** or **Update available**. A mod shows an update when its
version, file list, or the contents of a file it overwrites changed. A changed
`install_if_missing` config doesn't count, because your copy is kept anyway.
`brahmin-client list [--mods-dir <directory>]` shows the same marks.

Downloading an update removes the files the earlier version installed that
the new version no longer has. Choose **Uninstall selected mod…** in the GUI
or press **U** in the TUI to remove a mod's files. When the publisher stops
sharing a mod you installed, the downloader lists it above the catalog.
**Remove unpublished mods…** (**X**) uninstalls them. On the CLI, run
`brahmin-client uninstall <mod-id> [<mod-id> ...] [--mods-dir <directory>]`,
which works without the network.

Removal is cautious:

- Only files the record lists are removed.
- A file another installed mod also lists (ignoring letter case) stays.
- A file whose contents no longer match the record stays and is reported as
  kept, so your edits survive. A config the downloader preserved keeps the
  contents it was installed with in the record.
- Uninstalling waits until an interrupted install has finished.

Mods installed by version 0.20 or earlier aren't in the record. They show no
mark until you download them again; the downloader then records them without
removing anything.

### Progress, retries, and cancellation

While a download runs, the status line shows the current file, its position
in the bundle, bytes completed of the bundle total, and the transfer rate.
A failed transfer is retried up to three times, after 2 and 5 seconds, and
the status line shows the next attempt. The CLI prints the same status to
standard error every 2 seconds.

Choose **Cancel download** in the GUI or press **C** in the TUI. Installed
files are not changed. Files that finished downloading and verifying are kept.
The next download of a mod that uses them checks them again and skips
transferring them. Ending the process has the same effect.

### Staging and recovery

The downloader keeps its working files in `.staging/` inside the mods
directory:

| Path | Contents |
| --- | --- |
| `verified/` | Downloads that passed their size and SHA-256 check, named by SHA-256 |
| `partial/` | Transfers in progress, cleared at the start of each download |
| `download_queue.json` | Record of an install that is moving files into place |
| `installed_mods.json` | Mods this downloader installed, with each file's SHA-256 |
| `client.lock` | Lock that allows one downloader per mods directory |

Before moving files into the mods directory, the downloader records the
bundle in `download_queue.json`. If installation stops partway, for example
because of a crash or power loss, the next download finishes the recorded
install from the verified copies before starting new work. It does not need
the network to do this. The GUI and TUI report an unfinished install when
they open. A verified copy that is not installed stays in `verified/` until
a download uses it.

To free that space, choose **Clear kept downloads…** in the GUI or press
**K** in the TUI. The confirmation shows how many files and bytes will be
deleted. On the CLI, run `brahmin-client clear-kept [--mods-dir <directory>]`.
Clearing is refused while `download_queue.json` records an interrupted
install, because that install still needs the files. Mods that used the
deleted copies download them again.

The GUI and TUI cover catalog browsing, single-bundle downloads, updates, and
uninstalling. The Tauri desktop workflow, application downloads, persistent
queue, and self-update are still planned. The Windows executable is the downloader only.
