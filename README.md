<p align="center"><img src="docs/banner.png" alt="B for Brahmin Downloader: the pink two-headed brahmin badge with a download arrow" width="100%"></p>

# B for Brahmin Downloader

Current workspace version **0.38.0**.

**Linux Publisher.** Open the mod-pack JSON exported by B for Brahmin Config, review the files and their install paths, then publish to Proton Drive. Publisher builds the Windows installer after each publish. [Publisher workflow](docs/mod-packs.md#make-a-pack-on-linux)

**Windows Downloader.** Open the EXE from the publisher to download the pack, install files at the recorded paths, and apply the Fallout 76 config or view it for manual setup. Keep the same EXE for updates. [Player workflow](docs/mod-packs.md#install-or-update-a-pack)

## Curated mod packs and shared artwork

Publisher shows what will change before it uploads. It sends only the files the share needs and checks the result before making the pack available. The installer checks downloads, can undo its last pack change, and lets you review the Fallout 76 settings before saving. The Windows installer prototype finds Steam libraries and Xbox/Game Pass installs across drives, offers a folder picker, and includes NSFW choices, a walking Brahmin animation, and config actions. If both editions are detected, choose which copy to use. Steam uses `Fallout76Custom.ini` and Xbox/Game Pass uses `Project76Custom.ini`. End-to-end Steam and Xbox/Game Pass verification is pending. See the [implementation plan](plan.md) and [QA checklist](docs/qa.md).

To produce the reusable installer prototype, export `BRAHMIN_INSTALLER_PACK_ID`, `BRAHMIN_INSTALLER_PUBLIC_KEY`, and `BRAHMIN_INSTALLER_VIEWER_LINK`, then run `make windows-pack-installer`. Use a Viewer link without a separate custom password. The default output is `target/windows-pack/brahmin-pack-installer.exe`. Keep that filename for the double-click entry point. The EXE embeds the Viewer link and public key. Keep the private signing seed on Linux.

For the current implementation status and what remains before distribution, see the [release plan](plan.md#resume-from-the-0240-checkpoint).

Use `brahmin-admin pack-release` for release history, rollback, retirement, and retention. Releases stay retained until explicitly marked otherwise. Cleanup previews by default. The optional Trash action requires complete verified history and a seven-day grace period after the last reference is removed.

Open **Mod packs** in Publisher. Set the pack's Viewer link in **Advanced → Proton Drive settings**, then open **Pack settings** and enter the pack ID, its authenticated Drive folder, and the signing seed file path. To reuse the Manager's configured seed file and folder, start Publisher with `BRAHMIN_PACK_SIGNING_SEED` and `BRAHMIN_PACK_DRIVE_ROOT`. **Manage published releases** shows the history, restores an earlier release, stops downloads of the current one, and previews and confirms cleanup.

Use **Mod packs → Back up publishing keys and release history** to save a private copy of your seed, release history, and pack settings. You can also ask Publisher to save a fresh copy after release changes. [Backup setup](docs/mod-packs.md#back-up-your-pack)

Each publish rebuilds `brahmin-pack-installer.exe` and shows where it was saved. Send players that file. It installs future updates to the same pack. Use **Save Windows installer…** in Publisher to save a copy elsewhere. Publisher signs the EXE when Authenticode is configured.

For a distribution build, install `osslsigncode` and run `make windows-pack-installer-signed` with the same installer settings plus these environment variables.

| Variable | Value |
| --- | --- |
| `BRAHMIN_AUTHENTICODE_P12` | Path to the Authenticode certificate and private key in a PKCS#12 file |
| `BRAHMIN_AUTHENTICODE_PASSWORD_FILE` | Path to the PKCS#12 password file |
| `BRAHMIN_AUTHENTICODE_TIMESTAMP_URL` | RFC 3161 timestamp service URL |
| `BRAHMIN_AUTHENTICODE_CA_FILE` | Optional PEM trust bundle for the code-signing certificate |
| `BRAHMIN_AUTHENTICODE_TSA_CA_FILE` | Optional PEM trust bundle for the timestamp authority |

The signing target verifies the timestamped EXE before placing it in `target/windows-pack-signed/brahmin-pack-installer.exe`. Keep the Authenticode credentials and private pack signing seed on the publisher machine.

The Publisher and Downloader share a pink two-headed mascot from the sibling B for Brahmin branding repo. The desktop apps show the badge and an animated walking herd.

## Publish and browse presets

This section is about sharing single mods instead of a pack. Publisher keeps
these screens under **Advanced → Legacy Mod Catalog**. In the Downloader, start
`brahmin-client-gui.exe catalog-gui`.

To publish a saved B for Brahmin profile, export it from Profiles in the mod
manager. In the publisher, choose **Import saved profile…** to
preview the enabled mods in saved order and apply them as a downloader preset.
[Profile import guide](docs/publisher.md#import-a-saved-profile)

Keep each mod's metadata in the master list in `admin_catalog.json`.
In the publisher, use **Add mod…** to create a record. To reopen it, choose
**Edit mod** next to it. [Edit a mod](docs/publisher.md#edit-a-mod-in-the-catalog) **Choose files to share…** shows mod rows with expandable
file lists and a checkbox for the whole mod.
Open **Edit presets…** to queue preset adds, renames,
deletions, and membership edits. **Preview catalog update…** can publish only
the updated JSON or include selected files. Deleting a preset keeps its
mods and files. **Catalog tools → View remote catalog files** compares the
public Drive file list with the published catalog and lets you move a
selected remote file to Proton Drive Trash.
[Publisher guide](docs/publisher.md#edit-presets-in-the-publisher)

Choose a preset above the downloader's mod list. Use **Refresh catalog** to check for changes after the publisher updates
the catalog. [Downloader guide](docs/downloader.md#presets-and-catalog-refresh)

**Preview catalog update…** shows a preview of every public write before anything
is uploaded. On the CLI, add `--dry-run` to `publish` to print it and stop.
The public catalog follows the private catalog. Changed files upload to new
content-addressed paths, and unshared mods are removed from the catalog. Old
files stay on Drive until **View remote catalog files** moves them to Trash. Each publish
first saves the outgoing catalog privately, and **Restore an earlier public catalog…** republishes a saved one.
[Publish preview](docs/publisher.md#select-generate-and-publish) ·
[Update and remove mods](docs/publisher.md#update-and-remove-published-mods) ·
[Roll back](docs/publisher.md#roll-back-the-public-catalog)

Downloads show progress and transfer rate, retry failed transfers, and can
be cancelled with **Cancel download**. Verified files
are kept for the next attempt, and an install interrupted while moving files
into place finishes on the next download. **Clear kept downloads** deletes those kept copies to free disk space.
[Progress and recovery](docs/downloader.md#progress-retries-and-cancellation)

The downloader remembers what it installed in each mods directory. The
catalog marks those mods **Installed** or **Update available**. An update
removes the files its new version no longer has. **Uninstall selected mod** removes a mod, and **Remove unpublished mods**
removes installed mods the publisher stopped sharing. Files you changed, and
files another installed mod uses, are always kept.
[Updates and uninstalling](docs/downloader.md#updates-and-uninstalling)

Queue several mods with **Add to queue** or **Queue missing and
outdated**, then **Download queue** installs them one after
another. The queue is saved in the mods directory. The **Apps** tab
saves this platform's build of each shared B for Brahmin app into
`B-for-Brahmin apps` in Downloads (`--apps-dir` or `BRAHMIN_APPS_DIR` to
change it). The downloader shows the last catalog it loaded at startup, and
offline. [Queue, apps, and saved catalog](docs/downloader.md#download-queue)

To share B for Brahmin apps, add their Linux and Windows builds with
`brahmin-admin app-set`, then publish. Changed builds upload to
`apps/<sha256>/` and appear in the public catalog's `apps` list.
[Publish apps](docs/publisher.md#publish-b-for-brahmin-apps)

## Search for Nexus Mods links

In the publisher's **Add mod** or **Edit mod** form, enter a mod name and
choose **Search Nexus Mods**. The app queries Nexus Mods
directly and shows up to six Fallout 76 results without a key. Choose
a result to fill the URL or also copy the Nexus name and version, then
choose **Save mod**. **Search in browser** opens DuckDuckGo. [Optional personal Nexus Mods key](docs/publisher.md#optional-personal-nexus-mods-key)

## Build with Make

Run GNU Make from the repository root with stable Rust 1.96 or newer.

| Command | Build | Output |
| --- | --- | --- |
| `make linux` | Linux Publisher GUI | `target/linux-gui/release/` |
| `make linux-gui` | Linux Publisher GUI | `target/linux-gui/release/` |
| `make windows` | Windows Downloader | `target/x86_64-pc-windows-msvc/release/brahmin-client-gui.exe` |
| `make windows-gui` | Windows graphical downloader | `target/x86_64-pc-windows-msvc/release/brahmin-client-gui.exe` |
| `make windows-pack-installer` | Pack installer for one pack | `target/windows-pack/brahmin-pack-installer.exe` |
| `make windows-pack-installer-signed` | Signed pack installer | `target/windows-pack-signed/brahmin-pack-installer.exe` |
| `make all` | Linux Publisher and Windows Downloader | The platform output directories above |
| `make install` | Install Linux Publisher | `/usr/local/bin/` |
| `make deb` / `make rpm` / `make aur` | A Debian, Fedora or Arch package of the committed HEAD | `dist/` |

The Windows target uses `cargo xwin` from Linux and defaults to
`x86_64-pc-windows-msvc`. On a Windows host with the MSVC toolchain, use
`make windows WINDOWS_CARGO=cargo` in a POSIX-compatible Make environment.
Publisher is a Linux application. Set `TARGET_DIR` to change the
artifact directory.

## Install on Linux

`make install` installs `brahmin-admin-gui` to `/usr/local/bin` by default.
Open Publisher from your desktop menu or run `brahmin-admin-gui`. Override
`PREFIX` for a user-local install, or use `DESTDIR` to stage a package.

```sh
make install PREFIX="$HOME/.local"
make install DESTDIR=/path/to/package-root
```

`BINDIR` overrides the complete binary directory. For a system-wide install,
run the install target with permissions to write to `/usr/local/bin` and with
Cargo available in the command's environment. The install adds app-menu
entry and icons for Publisher.

To install a system package instead, build one from the committed checkout.
Each target needs that distro's packaging tools (`devscripts` and `debhelper`,
`rpm-build`, or `base-devel`) and rustup, and writes the package to `dist/`:

```sh
make deb && sudo apt install ./dist/b-for-brahmin-downloader_*.deb      # Debian and Ubuntu
make rpm && sudo dnf install ./dist/b-for-brahmin-downloader-*.rpm      # Fedora
make aur && sudo pacman -U dist/b-for-brahmin-downloader-*.pkg.tar.zst  # Arch
```

## Local development

Install Rust 1.96 or newer with Cargo, rustfmt, and Clippy. From the repository root:

```sh
cargo build --workspace --locked
cargo test --workspace --locked
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo doc --workspace --no-deps --document-private-items
cargo audit
cargo update --dry-run --verbose
cargo run --locked -p brahmin-core --bin proton-spike -- --help
```

## Project documentation

- [Mod packs](docs/mod-packs.md) covers making, publishing, installing, and backing up a pack.
- [Windows Downloader](docs/downloader.md) covers the mod catalog, presets, manual refresh, and the client interfaces.
- [Shared core](docs/core.md) describes manifest validation and catalog imports.
- [Linux publisher](docs/publisher.md) covers Drive setup, the master catalog, presets, publishing, and backups.
- [Proton Drive QA](docs/qa.md) covers live public downloads, authenticated publisher operations, and recorded QA results.
- [Code and dependency review](docs/review.md) records publisher risks, RustSec advisories, and upgrade candidates.
- [Security check](docs/security-audit.md) records the latest security review and open dependency advisories.
- [Repository guidelines](AGENTS.md) cover code style, documentation, testing, and versioning.
- [Implementation plan](plan.md) defines the data contracts, architecture, and remaining milestones.

Use the `development` branch and commit each completed milestone there. Bump
the shared workspace version for each milestone or patch. Run
`brahmin-client-gui.exe --version`, `brahmin-admin-gui --version`, or `proton-spike --version`
to check a built binary.
