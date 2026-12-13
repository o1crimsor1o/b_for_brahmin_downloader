# Windows Downloader

For the normal Windows pack workflow, open the EXE saved by Publisher and follow the [pack installer guide](mod-packs.md#install-or-update-a-pack). Without arguments, `brahmin-client-gui.exe` also opens the pack installer window: a pack saved by an earlier version, or a note on where to get an installer. The older individual-mod catalog opens with the explicit `catalog-gui` command.

## Pick and download a mod

1. Run `brahmin-client-gui.exe catalog-gui` to open the individual-mod catalog.
2. Open **Settings**, paste the full Viewer link including the part after `#`, and choose **Apply**. An EXE saved by Publisher already has its link built in. Enter a password only if you were given one separately.
3. Use the mod folder Downloader found, or choose an existing folder. Leave the folder blank if you only want to look.
4. Pick a mod and choose **Install or update selected mod**. Open **Help** if you get stuck. Use **Error log** to read what failed.

Open the [pack installer guide](mod-packs.md#install-or-update-a-pack) for pack installation steps.

## Presets and catalog refresh

Choose a preset above the mod catalog.
Preset names, membership, and mod order come from the published catalog.

Choose **Refresh catalog** to fetch
the latest published manifest. The status reports whether the catalog
updated or was already current. The downloader keeps your active preset
and selected mod when they remain available, and keeps displaying the
last loaded catalog if a refresh fails.

## Build and run on Windows

From the repository root on Linux, run `make windows` with stable Rust,
`cargo-xwin`, LLVM (its `llvm-rc` embeds the app icon), and the
`x86_64-pc-windows-msvc` Rust target installed.
The Windows GUI draws through the Windows desktop using CPU rendering, without requiring OpenGL, Direct3D, or a GPU.
The desktop Downloader is at `target/x86_64-pc-windows-msvc/release/brahmin-client-gui.exe`. On a Windows development host, build it with `cargo build --locked --release -p brahmin-client` using the MSVC toolchain.

From PowerShell in the directory containing the executable:

```powershell
.\brahmin-client-gui.exe catalog-gui --mods-dir 'C:\path\to\mods'
.\brahmin-client-gui.exe --version
.\brahmin-client-gui.exe list
.\brahmin-client-gui.exe download mod-id --mods-dir 'C:\path\to\mods'
```

Set `BRAHMIN_SHARE_PASSWORD` if the Viewer link has a separate password. Use the
complete ID printed by `list` and install any prerequisites shown by the client.
For Proton Drive QA, use the dummy share and a scratch directory. Its fixture
is transfer test data and should stay out of a game installation.


## Settings and Error log

Desktop Settings fields use larger text and give long links and paths room
to expand with the window.

Open **Help** for a walkthrough
of connecting to the share, browsing presets, refreshing the catalog, and
downloading.

Open **Settings** to enter the
Viewer link. Paste the full link including the part
after `#`. The app has no default link unless Publisher built it for a pack. Fill in **Share password** only if the publisher supplied a separate
password. Choose an existing **Mods directory**, or leave it blank to browse
the catalog. Applying the settings loads the catalog.

Settings apply for the current session. To prefill them at startup, use
`BRAHMIN_SHARE_URL`, `BRAHMIN_SHARE_PASSWORD` and `--mods-dir` as needed.
Open **Error log** for the last 30
errors and their causes. The log is held in memory, with the configured
Viewer link, token, fragment, and separate password redacted.

## Status and About

The panel below the mod list shows current activity and errors
as they happen. The latest error appears first, including its cause. Scroll
the panel with the mouse. **Error log** opens a larger view of the same history.
The animated bottom bar shows the current catalog or download status, including
completion messages. Open **About** to see the app version, build target, profile,
Rust compiler, Git revision and date, resident memory, mods directory,
catalog timestamp, and available mod count. Return with **Catalog**.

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
the new version no longer has. Choose **Uninstall selected mod…** to remove a mod's files. When the publisher stops
sharing a mod you installed, the downloader lists it above the catalog.
**Remove unpublished mods…** uninstalls them. On the CLI, run
`brahmin-client uninstall <mod-id> [<mod-id> ...] [--mods-dir <directory>]`,
which works without the network.

Removal is cautious:

- Only files the record lists are removed.
- A file another installed mod also lists (ignoring letter case) stays.
- A file whose contents no longer match the record stays and is reported as
  kept, so your edits survive. A config the downloader preserved keeps the
  contents it was installed with in the record.
- Uninstalling waits until an interrupted install has finished.

### Download queue

**Add to queue** queues the selected mod. **Queue
missing and outdated** queues every mod in the preset that isn't
installed or has an update. **Download queue** installs them one at a
time. The status names the mod in progress. Each mod leaves the queue once it
is installed. A failed mod stays queued while the rest continue, and its error
goes to the Error log. **Cancel** stops the queue and keeps the remaining mods
queued. **Empty queue** clears it. The queue is saved in
`.staging/queued_mods.json`, so it survives a restart. Start it with **Download queue**. Each mod still gets its own disk-space check.

### Apps

The **Apps** tab lists the B for Brahmin apps the
publisher shares. **Download selected app** downloads this platform's
build, verifies its SHA-256, makes it executable on Linux, and saves it in the
apps folder: `--apps-dir`, else `BRAHMIN_APPS_DIR`, else `B-for-Brahmin apps`
in Downloads. `.brahmin-apps.json` there records each saved build, so apps
show **Saved** or **Update available**. An update replaces the earlier build
and removes it if its name changed. A same-named file the downloader didn't
save is never replaced. On Windows, close the app before saving its update.
On the CLI, `brahmin-client app <app-id> [--apps-dir <directory>]` saves an
app and `list` shows the apps.

### Saved catalog

The downloader keeps the last catalog loaded from each link in its cache
folder, named by the link's SHA-256 so the link isn't stored. At startup it
shows that catalog while it checks for updates. If the share can't be
reached, the GUI keeps showing it, and `list` prints it with a note.

Mods installed by version 0.20 or earlier aren't in the record. They show no
mark until you download them again; the downloader then records them without
removing anything.

### Progress, retries, and cancellation

While a download runs, the status line shows the current file, its position
in the bundle, bytes completed of the bundle total, and the transfer rate.
A failed transfer is retried up to three times, after 2 and 5 seconds, and
the status line shows the next attempt. The CLI prints the same status to
standard error every 2 seconds.

Choose **Cancel download**. Installed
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
| `queued_mods.json` | Mods waiting in the download queue, in order |
| `client.lock` | Lock that allows one downloader per mods directory |

Before moving files into the mods directory, the downloader records the
bundle in `download_queue.json`. If installation stops partway, for example
because of a crash or power loss, the next download finishes the recorded
install from the verified copies and records the mod before starting new work. It does not need
the network to do this. The GUI reports an unfinished install when
it opens. A verified copy that is not installed stays in `verified/` until
a download uses it.

To free that space, choose **Clear kept downloads…**. The confirmation shows how many files and bytes will be
deleted. On the CLI, run `brahmin-client clear-kept [--mods-dir <directory>]`.
Clearing is refused while `download_queue.json` records an interrupted
install, because that install still needs the files. Mods that used the
deleted copies download them again.

The GUI covers catalog browsing, single-bundle downloads, updates, and
uninstalling, a saved download queue, and app downloads. The Tauri desktop
workflow, concurrent downloads, speed limits, and self-update are still
planned. The Windows executable is the downloader only.
