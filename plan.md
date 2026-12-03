# Current plan — one curated Fallout 76 pack

Publish from B for Brahmin on Linux. Friends keep one Windows EXE and reopen it to install or update the current pack on Steam or Xbox/Game Pass. Pack changes do not require a new EXE. Release a new EXE for installer fixes or features. The historical plan below documents the existing catalog tools. Reuse their Proton backend, hashing, and native UI components.

## B for Brahmin

- Replace Share and Export on the Mods screen with **Make mod pack** in the Linux GUI and TUI. Save an **NSFW** toggle and **Pack Files** settings per mod across restarts and profiles. Existing mods start unmarked. Capture currently installed and enabled mods in the manager's master load order, resolving deployment aliases to real archive names and preserving each archive's list assignment.
- In **Pack Files**, show managed archives, **Add File** for mod-specific configs, and **Add Dependency** for shared bundles. Confirm install destinations. For example, attach the VATS Priority JSON to its mod and link the reusable xScal loader and address-library bundle. Preview consumers of each dependency.
- Discover candidate xScal files in the configured game folder and offer browsing. Identify dxgi.dll before treating it as xScal. Save explicit bundles of plugins, signatures, configs, and data. Exclude logs, cache, saved state, and authentication data by default. Record tested loader and plugin versions and compatible game builds and storefronts.
- Reopen the saved publishing setup, refresh the enabled mod selection, and show changes since publication. Preview default and NSFW selections, download sizes, archive lists and their length checks, sources, destinations, and dependencies. Link issues to **Pack Files**. Offer **Open Publisher Setup** if Proton checks fail. Keep routine publishing in Make mod pack.

## Incremental Linux publishing

- Check available staging space and show space required before taking a snapshot. Show **Checking local files** separately from uploading. Hash staged bytes with SHA-256, including files whose sizes and timestamps are unchanged. Review and upload the same snapshot. Retain it for retry and clean it up after completion or when an abandoned draft is discarded.
- Store payloads by full SHA-256. Keep real filenames and Windows destinations in the manifest. Compare hashes, destinations, archive order and list assignments, NSFW flags, dependencies, and compatibility before assigning a release number. Ignore local source paths and generated timestamps. Preview uploads, reused files, removals, metadata-only changes, and total upload bytes.
- Upload only new, changed, or missing payloads. Check the Viewer listing and size for previously verified objects. Fully hash new, repaired, or suspect objects through the Viewer link. Reuse retained payloads for renames and re-added mods. An identical, intact release reports **No changes to publish**. Repair missing objects for an unchanged release without issuing a duplicate release.
- Serialize publishing and cleanup for the pack. Retain payloads referenced by the current release, rollback releases, or pending publishes. If a required payload cannot be repaired from the snapshot, stop before promotion.

## Linux publisher and trusted current release

- Pass a versioned JSON handoff directly to brahmin-admin with mod IDs, NSFW flags, ordered archive names and list assignments, sources, typed destinations, dependencies, and compatibility. Block missing required files and Windows destination collisions. Flag possible personal data. Record source, version, and redistribution status. Require individual approval for executable files and reuse it only for the same hash and destination. Upload a staged snapshot and return changed files for review.
- Use one permanent pack ID. Publish immutable versioned manifests and payloads with sizes and SHA-256 hashes. Verify through the recipient's Viewer link, then replace one signed current-release record as the last remote write. Sign the pack ID, monotonically increasing publication number, release version, manifest path and hash, and minimum installer version or an unavailable state. Persist the highest verified publication number on Windows and reject older records. An intentional rollback publishes a higher number pointing to a retained known-good release.
- Keep signing credentials on Linux and back up the private key. Embed the verification key and long-lived read-only share link in the EXE. Document key and link recovery, including when a replacement EXE is needed. Keep previous releases needed for rollback. Retiring the current release publishes a signed unavailable record or promotes a known-good release.
- Show checking, upload, verification, and publication progress. Persist the intended promotion and verified progress. After a timeout, fetch and verify the signed current record. If it matches the intended promotion, mark the publish complete with the same publication number. Otherwise resume from the last verified step. Build the Windows template through the installer release workflow, code-sign the final EXE when configured, and show signing status and **Open EXE Folder**.

## Windows installer

- Open to the current pack with **Install Current Pack**, **Update Pack**, or **You're Up to Date**. Detect Steam and Xbox/Game Pass and offer a folder picker. Check build, write access, space for staging and backups, a running game, and concurrent installers before downloading. Use normal user permissions. Explain each blocker and provide a next action. If Proton is unavailable, leave the installed pack usable. If the installer is too old, explain before downloading payloads.
- Verify the signed record, manifest hash, and selected payload hashes before changing files. Reuse verified downloads and matching local files. Download only missing or changed bytes and apply metadata-only updates without downloading identical payloads. For an updated mod config, compare local bytes with the last installed hash. Back up and replace an unedited copy. Keep a player-edited copy by default and offer to apply the published copy. Treat NSFW choices as install preferences. Keep them off by default, remember surviving choices on updates, leave new NSFW mods unchecked, and require explicit opt-in for NSFW dependencies. Resolve shared bundles once.
- Limit destinations to validated game and Fallout 76 Documents paths, checking Windows path collisions and symlink or junction escapes. Install archives in Data. Install xScal's dxgi.dll and xscal.ini beside the executable, plugins in Data/XSCAL/Plugins, and the storefront and build-matched address library in Data/XSCAL/AddressLibrary. Filter supplied loadorder.txt to selected plugins while preserving unrelated entries. Offer to skip mods blocked by incompatible dependencies when the rest can install.
- Install packaged ReShade as d3d11.dll. Offer to move an identified ReShade dxgi.dll only if its destination is free, with confirmation and a backup. Show unknown DLL conflicts before applying. Send clean installs directly to progress and ask before replacements, removals, or known changes to load-order winners.
- Show stage and byte progress with a Brahmin carrying cargo. Save recovery records and backups before writing. Roll back failures and recover on relaunch before retrying. Track pack ownership for updates, NSFW opt-out, and **Undo Last Install**. Preserve player-edited files and dependencies still needed. Provide **Copy Error Details** with version, storefront, build, failed step, and next action, omitting secrets, usernames, and full paths.

## Finish or undo the config

- Write one EDIT_ME_ModPack_Archive.ini beside the storefront’s custom INI in the actual Windows Documents/My Games/Fallout 76 folder, including redirected Documents. Include [Archive], bInvalidateOlderFiles=1, and the populated sResourceArchive2List and sResourceIndexFileList for the installed selection, using real names in master order.
- Offer **Copy Ready-to-Paste Config**, **Open Custom INI**, and **Open Config Folder**. Use the default text editor with Notepad fallback and offer **Create and Open** if absent. Read the current INI each time. Preserve unrelated keys and archives, remove stale pack entries, and give an example and exact manual edits for ambiguous files.
- **Do It for Me** previews the same merge and asks for confirmation. Refresh the preview if the file changed, back up the INI, and save atomically. **Check My Config** reports missing or stale entries, incorrect order or list assignment, and duplicate sections. After undo, offer both config choices to restore prior pack entries or remove only the undone entries while preserving later edits.

## Current implementation status

- Linux publisher prototype builds and previews manifests, signs releases, and uploads and verifies changed payloads before promoting the current record. The publisher journals pending promotions and exposes release history, rollback, and retirement through the CLI. The CLI can also unretain releases and preview or trash eligible payloads after seven days. Publisher GUI controls and live Proton QA remain pending.
- B for Brahmin GUI exports a draft with real archive names and both load-order lists. Per-mod NSFW flags persist in the manager GUI and are exported. The reviewed publish handoff works when configured through the publisher environment. The manager GUI has a dedicated editor for reusable dependency bundles with explicit file destinations and linked mods. Shared files are included once and follow the selected consuming mods. The bundle editor captures tested versions and storefront/build-to-library mappings.
- The client verifies signed release records and stages missing payloads in a cache. The CLI can apply, update, recover, and undo pack-owned files in explicitly selected game and Documents directories. The prototype pack GUI checks Steam registry roots and library manifests, secondary-drive Xbox locations, Xbox install-root markers, and registered packages. It offers a folder picker and lets players choose when both editions are detected. Config actions use the selected storefront’s INI. It supports individual NSFW opt-ins, the branded rider animation, and the archive snippet, merge preview, backup, apply, and config check. The reusable EXE has a build target. The installer checks game processes and free space and exposes GUI undo with config cleanup. The installer checks the executable version against the declared xScal mapping before downloading and selects its matching library. The Linux publisher verifies the embedded build in v2 xScal address libraries. Before applying the pack, the installer compares the selected library's PE timestamp and image size with the game executable. Embedded storefront checks, skipping incompatible mods, guided conflicts, code-signing automation, and native verification remain pending.
- Publisher and Downloader GUIs use the shared high-resolution badge generated by the sibling branding repository. The approved illustration of a cow-costumed rider draped over the pink brahmin is available for the planned installer progress screen. Terminal title bars use the compact half-block badge. At 35 columns by 38 rows or larger, their status area animates the 35-column coloured rider sprite. Smaller layouts use the compact walking animation. See the sibling branding plan for the app-by-app rollout.

## Resume from the 0.24.0 checkpoint

The manager GUI exports xScal bundle build mappings. The installer checks the selected executable version before downloading, selects the declared library for that storefront, and blocks an incompatible update without modifying the installed pack. The publisher CLI journals promotions, supports history, rollback and retirement, and previews or trashes eligible payloads after the seven-day grace period.

After the 0.24.1 publisher build check and the 0.24.2 executable identity check, complete embedded storefront validation and add an explicit **Skip Affected Mods** preview. The manifest needs file ownership for standard mods as well as optional mods to calculate a safe skip. Then finish backed-up config replacement, confirmed ReShade moves with recovery, and GUI release controls. Keep unknown DLLs untouched and the current installation as the default when an incompatible update is detected.

The last local checks passed 50 downloader workspace tests, manager compilation, and the Windows GUI cross-check. Live Proton cleanup and promotion, actual xScal version detection, and same-EXE install and update on native Steam and Xbox/Game Pass remain unverified. Run them against a disposable share before distribution. See [QA](docs/qa.md#remaining-release-work).

## Remaining release work

### xScal compatibility

- Add an xScal bundle type to the manager's dependency editor. Record tested loader and plugin versions, supported storefronts and exact executable versions, and the address library for each combination. Carry these through draft review to the signed manifest. Validate embedded build and storefront metadata where available and use the library filename as a hint.
- Read the selected executable's version before downloading. Resolve the loader, plugins, and library together. Require compatibility metadata for new xScal payloads and continue accepting existing ordinary-file manifests. If the build is unreadable or unsupported, identify the affected mods and offer **Skip Affected Mods** when the rest can install. Recalculate dependencies, plugin order, archive lists, and download size. Show proposed removals and require confirmation on updates. Default to keeping the installed pack.

### Installer preflight and recovery

- Check both game processes and free space on each affected volume for missing downloads, backups, and temporary replacements. Recheck activity and destinations before writing. Show a clear next action for each blocker.
- Explain conflicts before applying. Keep player-edited configs by default, with a confirmed backed-up replacement option. Offer to move dxgi.dll to d3d11.dll only if a known ReShade hash identifies it and the destination is free. Preserve unknown DLLs and offer to skip affected mods when possible.
- Journal replacements and DLL moves before applying them. Recover interrupted work before a new operation. Add **Undo Last Install** to the GUI, preserving later player edits. Offer config cleanup and **Check My Config** against the selected storefront INI.

### Publisher history, rollback, and cleanup

- Persist history and the intended signed promotion per pack and Proton share before replacing the current record. On retry, verify the remote record first. Finalize an already accepted promotion with the same publication number. Stop if an unexpected publication is current.
- Add **Release History**, **Roll Back**, and **Retire Current Release**. Verify retained manifests and payloads before rolling back under a higher publication number. Publish a signed unavailable record when retiring. Existing installs remain usable offline.
- Retain releases by default. Preview reclaimed files and bytes. Under the publisher lock, move only pack-owned payloads to Trash at least seven days after their last current, retained, or pending reference is removed. Stop if history is incomplete or any required manifest fails verification.

### Verification and rollout

Run the regression scenarios in [the QA checklist](docs/qa.md#remaining-release-work). Before distribution, use the same EXE to install and update on native Steam and Xbox/Game Pass against a disposable Proton share.

---

# Historical catalog distribution plan

# AI-to-AI Implementation Plan: B-for-Brahmin Mod & App Distribution Ecosystem

> **DIRECTIVE TO IMPLEMENTING AGENT (Claude / ChatGPT):**
> This document is a technical specification for building a two-part Fallout 76 mod and application distribution system (~65GB+ library) backed by **Proton Drive** and integrated with the existing **B-for-Brahmin** ecosystem for a small, trusted group of users.
>
> * **Architecture Lock (Path B — Rust + Tauri):** Build a clean, standalone Rust workspace (`core` crate + `client` Tauri v2 app + `admin` Linux app). Reuse the existing **B-for-Brahmin** themes (default animated cows + secondary themes), directory conventions, config paths, and telemetry/stats styling directly from the `b-for-brahmin` codebase.
>
> * **No Hardcoded Mod Lists:** All mod/app metadata must be driven by a remote manifest (`fallout76_mods_versions.json`).
>
> * **Zero-Account Client Access:** End users must never need a Proton account. The Client App consumes a single public shared folder URL (`https://drive.proton.me/urls/<token>#<password>`) via `proton-drive-rs` (`ProtonDrivePublicLinkClient`), while the Linux Publisher App wraps the official `proton-drive` CLI v0.9.0 (`--json`) for authenticated uploads and moves.

## Current status

The workspace is at **0.22.0** on `development`. The
companion B for Brahmin exporter is at **0.38.0** on its `development` branch. Linux has separate publisher and downloader GUI and
TUI executables. Windows has separate downloader GUI and TUI executables.
Each variant also exposes CLI commands. See the
[build matrix](README.md#build-with-make).

| Area | Available now | Open work |
| --- | --- | --- |
| Shared native interfaces | Animated Brahmin status bar, Settings with larger desktop input fields, Help, session Error log with credential redaction, and About with compiler, target, profile, Git revision and date, and resident memory | Persistent settings and exportable redacted diagnostics |
| Linux publisher | CLI catalog import and planning, saved-profile import preview and apply in the GUI, TUI, and CLI, expandable upload selection and mod editing with direct Nexus Mods search, local manifest generation, verified initial and additive publishing, private catalog backup and restore in the CLI, GUI, and TUI, app publishing from the private catalog (`app-set`), in-app Proton Drive setup checks, queued preset edits, remote inventory with single-file and unreferenced-file trash, a binding publish preview in the GUI, TUI, and CLI (`--dry-run`), content-addressed replacement and unpublishing, and rollback to a saved public catalog | Editing apps in the GUI and TUI |
| Linux and Windows downloader | Library detection and destination override, publisher-defined presets and manual catalog refresh, verified single-bundle installs with disk-space checks and config preservation, live status and errors below the catalog, transfer progress and rate, retries, cancellation, verified staging reused across restarts with a clear-kept-downloads control, recovery of interrupted installs, Installed and Update available marks, removal of files an update drops, uninstalling single or unpublished mods, a saved sequential download queue, a cached catalog shown at startup and offline, and app downloads and updates into an apps folder | Concurrent downloads and speed limits, self-update, first-run app bootstrap |
| Release verification | 0.22.0 workspace tests (0.22.0 queue, apps, and cache not yet live-tested), 0.21.0, formatting, Clippy (default, TUI-only, GUI-only, and Windows), and live publisher and downloader runs on a disposable share ([QA](docs/qa.md)). Earlier milestones covered staged Linux installs, Windows cross-builds, Linux TUI smoke tests, and the Windows CLI under Wine | Current interactive Linux GUI and native Windows QA, live profile publishing and refresh, clean-machine packaging and upgrade checks |

Priorities for upcoming releases, in order:

1. **First-run setup.** The publisher checks CLI availability, account access,
   and whether the Viewer link matches the authenticated folder. Share
   credentials stay in `BRAHMIN_SHARE_URL` and `BRAHMIN_SHARE_PASSWORD`; an OS
   credential store is not planned. Remaining work is to remember ordinary
   settings across launches.
2. **Catalog maintenance.** Available in 0.19.0: the publish preview lists
   every public write and refuses stale plans. The public catalog follows the
   private catalog. New and changed files upload to `mods/<sha256>/<filename>`,
   so the live catalog keeps pointing at verified files during publication.
   Removed and replaced files stay on Drive until **Show remote** moves
   unreferenced files to Trash. The outgoing catalog is saved to the private
   archive before each publish, and **Roll back** republishes a saved one.
   Files remain public until a remote operation removes them.
3. **Long-transfer recovery.** Available in 0.18.0: bytes transferred, rate,
   and retry status; cancellation; verified staged files reused across
   restarts; and an install record that finishes interrupted installs.
   Available in 0.21.0: installed-version tracking, update cleanup, and
   uninstalling. Available in 0.22.0: a saved sequential download queue.
   Remaining work is concurrent downloads and a speed limit.
   Transfers restart a file from its first byte because the public-link
   client has no ranged downloads.
4. **Release readiness.** Verify install, launch, settings, keyboard navigation,
   and upgrades on clean Linux and native Windows systems. Document the
   publisher's external CLI requirement and review dependency advisories and
   outstanding file-placement and publisher concurrency findings.

The detailed sections below describe the target architecture and remaining
deliverables. The Tauri workflow, system tray, app distribution and
self-update remain planned. See the [QA results](docs/qa.md#recorded-results)
for what has been exercised.

Before public uploads, verify the Viewer link's folder ID against the
authenticated path, then use the verified ID for writes. Upload only
privately staged copies that match the catalog hash and size. Verify the
private backup destination's sharing state and ancestry through authenticated
metadata. Track unresolved upstream crypto advisories in the
[dependency review](docs/review.md#rustsec-results).

Bump the shared Cargo workspace version for each milestone or patch.
Use a minor bump for features and a patch bump for fixes.

## Saved profiles and downloader presets

Export a saved profile from B for Brahmin, then preview and apply it in the
publisher. A preset references enabled mods in their saved load order. Re-import
updates its membership and order while preserving catalog share selections.
The source library path and download destination can differ. The publisher
hashes the source and uploads it under the destination basename.

The 0.17.0 milestone passed 20 workspace tests, formatting, and Clippy with
warnings denied. A Linux scratch profile passed terminal export, publisher
preview and apply, CLI re-import, and local manifest generation. The check
covered saved order, enabled state, attachment path mapping, exclusion of
install-root files and game INI snippets, and config preservation policy.
A simulated publisher test verified the remote upload filename and bytes.
Both mod-manager binaries built, and its tests passed with one existing
translation coverage check skipped. Live Proton Drive publishing and
downloader refresh of the imported preset remain pending for this milestone.

## 1. Architecture Overview & Tech Stack

### Chosen Tech Stack (Rust Workspace)

Organize the repository as a Cargo workspace with three members:

1. **`brahmin-core` (Shared Rust Library):**

   * Data schemas (`fallout76_mods_versions.json`, `admin_catalog.json`, `b_for_brahmin_export.json`, `installed_mods.json`, `download_queue.json`).

   * Streaming SHA-256 hasher, case-insensitive cross-mod filename collision checker, `b_for_brahmin_export.json` validator + non-destructive catalog merger, and B-for-Brahmin directory detection logic.

   * **Isolated `ProtonBackend` Trait (Mandatory):** Abstract all Proton Drive interactions behind a strict 4-method async Rust trait so the transport layer can be swapped cleanly if Proton's upcoming late-2026/early-2027 cryptographic model migration requires switching implementations:

     * `list_shared_folder(share_url) -> Result<Vec<RemoteEntry>>`

     * `download_file_stream(share_url, relative_path, dest_writer, rate_limiter) -> Result<()>`

     * `upload_file(local_path, remote_path, conflict_strategy) -> Result<()>`

     * `move_file(remote_src, remote_dst) -> Result<()>`

2. **`brahmin-client` (Linux & Windows — Rust + Tauri v2):**

   * **Backend:** Rust using `proton-drive-rs` (`ProtonDrivePublicLinkClient`) implementing the read-only methods of `ProtonBackend`, plus native Tauri v2 system tray (`tray-icon`), `tauri-plugin-single-instance`, and native OS notifications.

   * **Frontend:** Lightweight WebView UI reusing the existing **B-for-Brahmin** theme CSS, animated cow assets, and secondary themes directly, plus the embedded two-headed Brahmin startup loading screen.

3. **`brahmin-admin` (Linux-Only — Rust Tauri GUI or `ratatui` TUI):**

   * **Backend:** Rust implementing the write methods of `ProtonBackend` by wrapping the official `proton-drive` CLI v0.9.0 (`--json`), avoiding custom authenticated SRP/keyring plumbing.

   * **Frontend:** Tauri GUI (reusing the same B-for-Brahmin themes) or `ratatui` TUI with the ASCII/Unicode two-headed Brahmin splash screen.

### Proton API Compliance Rules

* **Required App Version Header:** Set `x-pm-appversion: external-drive-brahmin@{version}` (using the `external-drive-` prefix so Proton's API does not reject requests with `Code 2064: Invalid section name`).

* **No Proton Branding / No Polling:** Do not display Proton logos in the UI, and never run aggressive background polling loops against Proton Drive.

### Storage & Delivery Backend (Proton Drive)

* Host all **shared** mod archives, B-for-Brahmin family binaries, and `fallout76_mods_versions.json` inside a **single shared root folder** with **Viewer** permissions.

* Maintain a sibling **private archive folder** (e.g., `/my-files/Fallout76_Private_Archive/`) outside the shared root so unshared mods remain backed up without being publicly accessible through the shared link, and so `admin_catalog.json` can be backed up privately at a configurable remote path.

* Because sharing is set at the parent folder level, adding new mods or updating `fallout76_mods_versions.json` does **not** require toggling per-file share links.

* **Operational Quota Note:** Because replacing multi-GB `.ba2` archives can silently consume storage if Proton Drive retains old revisions, shorten or disable **Version history** in Proton Drive web settings (**Settings -> All settings -> Version history**) and enforce `--file-conflict-strategy replace` in the Publisher App.

### Phase 0: Proton Drive Spike and Deferred Live Verification

Build a minimal Rust CLI spike in `brahmin-core`. Run the following live verification during Phase 4 QA:

1. **Public Shared Folder Decryption & Relative-Path Streaming (`proton-drive-rs`):** Open a real public shared folder URL (`https://drive.proton.me/urls/<token>#<key>`) with zero user credentials via `ProtonDrivePublicLinkClient`, list the decrypted folder tree, and stream-download a test `.ba2` subfile and `fallout76_mods_versions.json` by relative path straight to disk while verifying SHA-256 on the fly.

2. **SDK Upload, Replace & Move Operations (`proton-drive` CLI v0.9.0):** Confirm uploading/replacing files into the shared root folder via `proton-drive filesystem upload --folder-conflict-strategy merge --file-conflict-strategy replace --json` and moving files between the shared root folder and `/my-files/Fallout76_Private_Archive/` preserves folder-level sharing automatically without accumulating storage-bloating revisions.

## 2. Data Contracts

### 2A. Published Client Manifest: `fallout76_mods_versions.json`

This file lives at the root of the shared Proton Drive folder alongside the uploaded files. It is the single source of truth for the Client App.

#### Schema Requirements

* **Published-Only Filtering:** `fallout76_mods_versions.json` **must only contain shared/enabled mods and apps**. Any mod marked as "not shared" in the Admin Console must be **omitted completely** from this file (tracked only in the Publisher App's master catalog, `admin_catalog.json`).

* **Relative Path Lookup:** Every file entry specifies its `filename` (destination path relative to the B-for-Brahmin mod folder, using `/` slashes) and its relative `path` inside the shared Proton Drive folder (e.g., `"mods/named.ba2"`) so the Client App can pull individual subfiles from the single shared folder link without per-file share URLs. Since 0.19.0 the publisher writes new and changed files to `mods/<sha256>/<filename>`. A changed file therefore never reuses a path the live manifest references, and clients must treat `path` as opaque.

* **No Cross-Mod Filename Collisions:** Every published file destination (`filename`) across all active mods in `fallout76_mods_versions.json` **must be unique (case-insensitively)** so mods cannot overwrite each other on Windows NTFS or break during orphan cleanup.

* **Multi-File Mod Bundles:** A single logical mod may consist of one `.ba2`, multiple `.ba2` files, or a mix of `.ba2` and `.json`/`.ini` config files (e.g., `named.ba2` + `namedconfig.json`). Selecting a mod in the client **must** queue and download *all* files in its `files` array.

* **Per-File Update Policy (`update_policy`):** Each file in a bundle declares how updates treat existing local copies:

  * `"overwrite"` (default for `.ba2` archives and binaries): Always replace the local file when the remote SHA-256 changes.

  * `"install_if_missing"` (default for editable `.json` / `.ini` configs): Install on first download, but **never overwrite** an existing user-modified file during updates (and ignore hash differences on these files when computing `Update Available` status).

* **Exact Byte Sizes (`size_bytes`):** Required on every file entry to drive pre-flight disk space validation, queue progress calculations, and ETA estimates.

* **Separation of Concerns:** Keep `apps` (B-for-Brahmin family, including the downloader client itself) and `mods` (Fallout 76 modules) in distinct top-level arrays.

* **Presets & Optional Dependencies:** Support predefined filter presets (`ALL`, `Current Rotation`, `No NSFW`) using ordered `mod_ids` on publisher-defined presets. Older presets use per-mod tags or built-in filters. Refresh compares the published `last_updated` and manifest contents. Use optional `requires` mod IDs so the client can surface missing prerequisites when selecting individual mods.

```json
{
  "schema_version": 1,
  "last_updated": "2026-11-30T00:00:00Z",
  "presets": [
    { "id": "all", "label": "ALL" },
    { "id": "current_rotation", "label": "Current Rotation", "mod_ids": ["example-mod"] },
    { "id": "no_nsfw", "label": "No NSFW" }
  ],
  "apps": [
    {
      "id": "b-for-brahmin",
      "name": "B for Brahmin",
      "version": "1.0.0",
      "url": "https://example.com/b-for-brahmin",
      "files": [
        {
          "filename": "b-for-brahmin-linux",
          "path": "apps/b-for-brahmin-linux",
          "platform": "linux",
          "sha256": "<hex-hash>",
          "size_bytes": 12345678,
          "update_policy": "overwrite"
        },
        {
          "filename": "b-for-brahmin-windows.exe",
          "path": "apps/b-for-brahmin-windows.exe",
          "platform": "windows",
          "sha256": "<hex-hash>",
          "size_bytes": 12345678,
          "update_policy": "overwrite"
        }
      ]
    }
  ],
  "mods": [
    {
      "id": "example-mod",
      "name": "Example Mod",
      "version": "2.1.0",
      "nexus_url": "https://www.nexusmods.com/fallout76/mods/12345",
      "nsfw": false,
      "presets": ["current_rotation"],
      "requires": [],
      "files": [
        {
          "filename": "named.ba2",
          "path": "mods/named.ba2",
          "sha256": "<hex-hash>",
          "size_bytes": 45000000,
          "update_policy": "overwrite"
        },
        {
          "filename": "namedconfig.json",
          "path": "mods/namedconfig.json",
          "sha256": "<hex-hash>",
          "size_bytes": 2048,
          "update_policy": "install_if_missing"
        }
      ]
    }
  ]
}
```

### 2B. B-for-Brahmin Import Contract: `b_for_brahmin_export.json`

`brahmin-admin` must natively import JSON snapshots exported directly from **B-for-Brahmin** so enabled mod lists, multi-file bundles, and metadata flow into `admin_catalog.json` without manual re-entry.

```json
{
  "schema_version": 1,
  "source_app": "b-for-brahmin",
  "source_app_version": "1.4.0",
  "exported_at": "2026-11-30T21:30:00Z",
  "profile_name": "Current Rotation",
  "mods_root_dir": "/home/user/.local/share/b-for-brahmin/mods",
  "mods": [
    {
      "id": "perk-loadout-manager",
      "name": "Perk Loadout Manager",
      "version": "2.4.1",
      "enabled": true,
      "load_order": 1,
      "ini_list": "sResourceArchive2List",
      "nexusmods_url": "https://www.nexusmods.com/fallout76/mods/124",
      "nsfw": false,
      "tags": ["ui", "qol"],
      "requires": [],
      "files": [
        {
          "relative_path": "PerkLoadoutManager.ba2",
          "kind": "archive"
        },
        {
          "relative_path": "PerkLoadoutManager.json",
          "kind": "config"
        }
      ]
    }
  ]
}
```

#### Field Rules & Exporter Conventions

* **Required Fields:** `schema_version`, `mods_root_dir`, `mods[].id` (stable unique slug/UUID), `mods[].name`, `mods[].enabled`, and `mods[].files[].relative_path`.

* **Strongly Recommended Field:** `mods[].files[].kind` (`"archive" | "config" | "other"`), used by `brahmin-admin` to default `update_policy` (`"config"` -> `"install_if_missing"`, `"archive"`/`"other"` -> `"overwrite"`).

* **Optional Fields (Omit or `null` when unknown):** `source_app`, `source_app_version`, `exported_at`, `profile_name`, `mods[].version`, `mods[].load_order`, `mods[].ini_list`, `mods[].nexusmods_url`, `mods[].nsfw`, `mods[].tags`, `mods[].requires`. Exporters must use `null` rather than empty strings for unknown metadata so `brahmin-admin` preserves manually entered overrides.

* **No Pre-Hashing Required in Export:** B-for-Brahmin does not need to compute SHA-256 hashes or `size_bytes`; `brahmin-admin` hashes and sizes the files on disk from `mods_root_dir` during import.

* **Path Normalization & Safety:** `files[].relative_path` must use forward slashes (`/`) relative to `mods_root_dir`. `brahmin-admin` must reject absolute paths, `..` traversal segments, and automatically exclude (with a warning) any official Bethesda base archives matching `SeventySix*.ba2`.

## 3. Shared UX: Startup Loading Screen (Both Apps)

Both the **Client Downloader App** and the **Publisher / Admin App** must open with a themed startup loading / splash screen featuring an animated **two-headed Brahmin** while startup initialization runs asynchronously in the background.

### Animation Choreography

1. **Stage 1 — Looking Around (Active Loading Loop):**

   * Render a two-headed Brahmin centered on the splash screen matching the existing `b-for-brahmin` art style and active theme colors.

   * While background bootstrap tasks run (detecting B-for-Brahmin paths, loading local state/config, connecting to Proton Drive, fetching `fallout76_mods_versions.json` or loading `admin_catalog.json`), animate **both heads independently looking around** (e.g., left head glancing left/up, right head glancing right/at the left head, subtle ear twitches and blinks).

   * Display a clean, concise live status line beneath the Brahmin (e.g., *"Detecting B-for-Brahmin..."*, *"Connecting to Proton Drive..."*, *"Loading catalog..."*).

2. **Stage 2 — Eye Contact Beat (Ready Transition):**

   * Once initialization completes, trigger the transition animation: **both heads turn forward in unison to look directly at the user** (fourth-wall eye contact, optional quick synchronized blink).

   * Hold the forward-stare beat briefly (~400–600 ms) so the gag lands clearly, then smoothly fade/transition into the main application screen.

### Timing, Packaging & Rendering Constraints

* **Non-Blocking Async Startup:** Never delay real initialization behind the animation. Run all Rust startup I/O concurrently while Stage 1 loops.

* **No Flicker Minimum Duration:** If local startup finishes nearly instantaneously (e.g., cached startup in under 200 ms), enforce a short minimum display window (~1.2–1.5 s total) so the *look-around -> look-at-user* beat plays cleanly instead of flashing. Allow clicking or pressing `Esc`/`Space` to skip immediately once ready.

* **Embedded Self-Contained Assets (GUI):** Bundle the animated Brahmin artwork (animated SVG/Canvas/CSS rig) and reused B-for-Brahmin theme assets directly inside the Tauri binary so there are zero external asset dependencies, adapting colors/styling to the user's active theme.

* **TUI Equivalent (If Admin App is Built as a `ratatui` TUI):** Render an animated ASCII/Unicode frame-by-frame two-headed Brahmin splash sequence following the exact same choreography (heads scanning left/right/each other during init -> both heads snapping forward to stare at the user -> clearing into the main TUI layout).

* **Tray Reopen Behavior:** Show the loading screen on **cold app startup** only—restoring an already-running app from the system tray (or via the single-instance lock refocus) must open straight to the active UI immediately.

## 4. Application 1: Client Downloader App (`brahmin-client` — Linux & Windows)

### Packaging, Distribution & Self-Updates

* **Target Platforms:** Linux and Windows.

* **Format:** Self-contained single binary (Tauri v2 standalone `.exe` on Windows, AppImage or standalone binary on Linux; zero external runtime dependencies for the end user).

* **Startup & Bootstrap:** Displays the animated two-headed Brahmin loading screen (Section 3) while connecting to the single public shared folder URL via `ProtonBackend` (`proton-drive-rs`), fetching `fallout76_mods_versions.json` from the folder root on startup, and caching it locally for offline viewing/diffing.

* **Self-Update Resilience (External Fallback — Mandatory):** Check for Client App updates via the manifest's `apps` array **plus** a tiny unencrypted `client_version.json` / GitHub Releases URL outside Proton Drive (which can also optionally carry `"drive_share_url"` if the Proton link ever needs rotating). This guarantees clients can still self-update if Proton's late-2026/early-2027 cryptographic migration breaks older binaries.

* **Windows In-Place `.exe` Update Flow:** Because Windows locks running executables, self-updates on Windows must:

  1. Download the new binary as `<app>.new.exe` and verify its SHA-256 hash.

  2. Rename the currently running `<app>.exe` to `<app>.old.exe`.

  3. Rename `<app>.new.exe` to `<app>.exe`.

  4. Relaunch `<app>.exe` and delete `<app>.old.exe` on next startup.
     *(Note: Unsigned Windows binaries will trigger a SmartScreen prompt on first launch; document this for users or support optional code-signing in CI.)*

### Directory Detection & First-Run Flow (No "Save As" Pop-ups)

* **Silent Auto-Detection (Default):** On launch, silently detect the existing `b-for-brahmin` installation and its configured mod directory using the B-for-Brahmin app family detection logic. Never show a "Where to save this?" pop-up when downloading.

* **First-Run Bootstrap (Only when B-for-Brahmin is NOT found):**

  1. Present a one-time onboarding screen: *"B-for-Brahmin was not detected. Would you like to download and install B-for-Brahmin now, or select a custom mod directory?"*

  2. **Option A (Recommended):** Automatically download the platform-appropriate `b-for-brahmin` binary from the `apps` section of the manifest, run/initialize it to establish its mod directory, and bind all subsequent mod downloads to that directory.

  3. **Option B (Custom):** Allow the user to pick a custom target directory and persist it in settings.

* **Settings Override:** Power users can view or override the target mod directory at any time in the **Settings** view.

### Safe Download Pipeline, 65 GB Safeguards & Local State

* **Pre-Flight Disk Space Check:** Before starting a download batch, sum `size_bytes` for all queued files (excluding already-installed unchanged files and skipped `install_if_missing` configs) and check available free space on the target volume (requiring at least the total batch size + a 512 MB safety buffer). Block and display a clear warning showing required vs. available space if insufficient.

* **Same-Volume Staging (`.staging/`):** Create `.staging/` **inside the target B-for-Brahmin mod directory** (e.g., `<b_for_brahmin_mods>/.staging/`)—never in OS `/tmp` or `%TEMP%`—so moving verified files into place is an instant atomic rename on the same filesystem rather than a slow cross-drive copy.

* **Streaming Disk Writes & On-the-Fly Hashing:** Stream decrypted chunks straight to `.staging/<mod_id>/<filename>.part` while updating the SHA-256 hasher incrementally—never buffer multi-GB `.ba2` files in RAM.

* **Stage, Verify, Respect Config Policy, Then Move:**

  1. Resolve each file's `path` inside the shared Proton Drive root folder and stream-download every required file in a mod bundle into `.staging/<mod_id>/`.

  2. Verify the SHA-256 hash of every downloaded file against `fallout76_mods_versions.json`.

  3. Only once the entire bundle passes verification, atomically move files into the live B-for-Brahmin mod directory.

  4. For files with `"update_policy": "install_if_missing"`, skip downloading/overwriting if the file already exists locally. Expose a **"Reset Config to Default"** action on the mod row in the UI so users can deliberately re-download the stock config if desired.

* **Persistent Resumable Queue (`download_queue.json`):** Save the active download queue and per-file completion markers to disk continuously. If the app crashes, the user reboots, or Wi-Fi drops during a multi-hour 65 GB download, relaunching automatically resumes remaining files without redownloading already-verified ones.

* **Local State Tracking & Reference-Counted Orphan Cleanup (`installed_mods.json`):** Maintain a lightweight `installed_mods.json` in the mods directory's `.staging/` storing installed mod IDs, versions, and exact filenames with each file's SHA-256 and size. Only remove a file whose contents still match the record, so user edits survive.

  * Display **Installed** / **Update Available** badges in the UI (ignoring local edits to `install_if_missing` config files).

  * On mod updates or removals, compare the old file list against the new manifest and **delete orphaned files** (e.g., if a mod author renames a `.ba2` or removes an old file) **only after verifying no other installed mod in `installed_mods.json` references that filename (case-insensitively)**.

* **Rate-Limit Protection & Concurrency:**

  * **Global Download Speed Limit:** Default `Unlimited` (configurable in KB/s or MB/s), enforced **globally across all active streams** via a shared token-bucket limiter.

  * **Max Concurrent Downloads:** Default `2` (or `3`), hard cap at `6` (enforce `1 <= n <= 6`) to avoid tripping Proton Drive throttling during large batches.

  * **Automatic Retry:** Implement automatic retry with exponential backoff on HTTP rate-limit (`429`) or transient network errors.

* **Completion Modal & Desktop Notification:** When the **last** item in the active download queue finishes and is moved from `.staging/` into the live directory:

  * If the window is open/focused: trigger a pop-up modal instructing the user: *"Downloads complete! Open B-for-Brahmin to enable your new mods."*

  * If minimized to the system tray: fire a **native OS desktop notification** (Windows toast / Linux freedesktop notification) with the same message; clicking the notification restores the app window.

### Background Execution, System Tray & Single-Instance Lock (GUI)

Because downloading up to ~65GB of mods can take a long time, provide full system tray integration on both Windows and Linux—with a single-instance lock and a safe fallback for Linux desktops without tray support:

* **Single-Instance Lock (Mandatory):** Use `tauri-plugin-single-instance` (backed by Windows named mutex + IPC / Linux lockfile + Unix socket). If the user launches the executable while an instance is already running (e.g., hidden in the system tray), the second process must **immediately signal the running instance to restore and focus its window, then exit cleanly**—preventing concurrent access corruption on `.staging/`, `download_queue.json`, and `installed_mods.json`.

* **Close-to-Tray Option:** Add a *"Run in background / Minimize to system tray on close"* toggle in **Settings** (enabled by default while downloads are active, or always-on if the user prefers).

* **Tray Icon & Menu:** Clicking the window close button (`X`) hides the main window to the system tray instead of exiting. The tray icon must support:

  * Left-click / Double-click (or *"Open"* menu item) to restore and focus the main window.

  * Quick status tooltip (e.g., *"Downloading 3/12 mods — 42% (8.4 MB/s)"*).

  * Context menu actions: **Open**, **Pause / Resume All**, and **Quit** (which cleanly releases the single-instance lock and exits the process).

* **Linux Wayland / GNOME Fallback:** At startup, probe whether a system tray host (`StatusNotifierItem` / `AppIndicator`) is available. If none is detected, **never** silently hide the window into limbo—automatically fall back to standard **minimize-to-taskbar** (and show a note in Settings explaining that no system tray host was detected).

### UI / Navigation Structure (Reusing Existing B-for-Brahmin Themes)

1. **Catalog View (Home):**

   * **Preset Bar:** Quick-select buttons for `ALL`, `Current Rotation`, and `No NSFW` (populates or filters the selection/queue, showing total estimated download size).

   * **Separated Lists:** Visually distinct sections/tabs for **Apps** (B-for-Brahmin family) and **Modules/Mods**.

   * **Item Row Actions & Status:** Next to each app/mod name, display its status badge (`Installed` / `Update Available`), total bundle size, and provide:

     * External Link button (opens `nexus_url` for mods or `url` for apps in the system default browser).

     * Queue Toggle button (Add to Download Queue / Remove from Download Queue).

     * Optional **"Reset Config"** action (shown only for installed mods that include `install_if_missing` config files).

2. **Downloads View:**

   * Live view of active, queued, staging/verifying, completed, and failed downloads (with progress bars, total bytes remaining, per-file status, and hash verification status).

   * **Inline Controls:** Global Download Speed Limit (`Unlimited` default) and Max Concurrent Downloads (`2–3` default, max `6`), synced with Settings, plus **Pause / Resume All** and **Clear Completed**.

3. **Settings View:**

   * Mirror the **Download Speed Limit** and **Max Concurrent Downloads** controls.

   * **Run in Background (System Tray):** Toggle close-to-tray behavior (with automatic taskbar fallback notice if no Linux tray host is present).

   * **Target Directory Override:** View/change the detected B-for-Brahmin mod directory.

   * **Theme Switcher:** Reuse the existing **B-for-Brahmin theme (with animated cows, etc.)** as default, and include all other existing B-for-Brahmin themes.

4. **About View:**

   * The native About view shows version, resident memory, platform, mods directory, and the loaded manifest timestamp and mod count.
   * Live download speed and a manual app update check are planned.

## 5. Application 2: Publisher / Admin App (`brahmin-admin` — Linux-Only GUI or TUI)

### Core Responsibilities

* **Platform:** Linux only (Tauri GUI reusing B-for-Brahmin themes, or `ratatui` TUI).

* **Startup Splash Screen:** Launches with the animated two-headed Brahmin loading screen (Section 3—GUI animation if built with Tauri, or frame-by-frame ASCII/Unicode animation if built as a TUI) while loading `admin_catalog.json`, checking `proton-drive` CLI auth status, and fetching remote state.

* **Master Catalog (`admin_catalog.json`) with Configurable Proton Drive Backup:**

  * Maintain `admin_catalog.json` storing *all* mods (including `shared: true/false`, `update_policy`, Nexus URLs, presets, `requires`, and metadata) so unshared mods are preserved for the maintainer without leaking into the public client config.

  * Store a **configurable remote backup path** in Admin Settings (defaulting to `/my-files/Fallout76_Private_Archive/admin_catalog.json`).

  * **Leak Guardrail:** Reject or block any configured backup path located inside the public shared root folder so `admin_catalog.json` (and its unshared mod metadata) can never accidentally become public.

  * Automatically upload `admin_catalog.json` to the configured Proton Drive path at the end of every sync (and offer manual **Backup Now** and **Restore from Proton Drive** buttons for disaster recovery or setting up a new Linux machine).

* **Background Execution & Single-Instance Lock (If GUI):** Support the same single-instance lock, **Run in Background / Minimize to System Tray** option (with Linux taskbar fallback), and native Linux desktop notification when a long upload batch finishes.

* **CLI Integration & Quota Protection:**

  * Implement `ProtonBackend` write operations by wrapping the official `proton-drive` CLI v0.9.0 with `--json` output parsing.

  * **Always use `--folder-conflict-strategy merge --file-conflict-strategy replace`** when uploading mod archives and binaries so overwriting multi-GB `.ba2` files does **not** create revision history copies that silently bloat Proton Drive storage quota.

* **Directory Scanner & Hash Verifier:**

  * Accepts a local mod directory, explicit list of files, or a `b_for_brahmin_export.json` file.

  * Computes SHA-256 hashes and exact `size_bytes` for all local files.

  * Compares local hashes against `admin_catalog.json` and the published `fallout76_mods_versions.json` to flag each file's sync state (`unchanged`, `modified / needs upload`, `new`, `missing locally`, `not shared`).

  * Allows the user to toggle `shared: true/false` and `upload: true/false` per mod/file.

### B-for-Brahmin JSON Importer & Non-Destructive Merge Workflow

Provide an **"Import from B-for-Brahmin JSON"** action (file picker, drag-and-drop in GUI, or CLI path flag) consuming `b_for_brahmin_export.json` (Section 2B):

1. **Validation & Safety Filtering:**

   * Validate `schema_version` and required fields (`mods_root_dir`, `mods[].id`, `mods[].name`, `mods[].files[].relative_path`).

   * Reject absolute paths or `..` traversal in `relative_path`.

   * Automatically filter out any Bethesda base archives matching `SeventySix*.ba2` (case-insensitively) and show a warning notice if any were skipped.

   * Verify `mods_root_dir` exists on disk (allow the maintainer to select a substitute local root directory if the export was generated from a different mount point).

2. **Non-Destructive Matching & Merge Rules:**

   * Match incoming mods against existing entries in `admin_catalog.json` by stable `id`. If an incoming `id` is new but its `files[].relative_path` matches an existing manually-created catalog entry, surface a match suggestion so the maintainer can link them instead of duplicating.

   * **Preserve Manual Overrides:** Never overwrite existing non-empty fields in `admin_catalog.json` (`nexus_url`, `version`, `nsfw`, custom preset tags, or per-file `update_policy`) when the incoming export field is `null` or omitted.

   * **Preserve Visibility State:** Existing mods keep their current `shared: true/false` state on re-import. Newly imported mods default to `shared: true` (for `enabled: true`) or `shared: false` (for `enabled: false`), editable in the import preview before applying.

   * **Auto-Policy Mapping:** For newly added files, map `kind == "config"` -> `"update_policy": "install_if_missing"`, and `kind == "archive"` / `"other"` (or omitted) -> `"update_policy": "overwrite"` (falling back to extension heuristics `.json`/`.ini` -> `install_if_missing` when `kind` is omitted).

   * **Profile-to-Preset Sync (implemented):** Use Import profile in the GUI or TUI, or `import --preset` on the CLI. Preview the enabled mods in saved load order and the existing members that will be removed. Applying updates the preset membership in `admin_catalog.json` and retains the mod records.

3. **Disk Hashing & Import Diff Preview:**

   * Resolve every `relative_path` under `mods_root_dir`, compute SHA-256 and `size_bytes`, and run the case-insensitive cross-mod collision check.

   * Present a reviewable **Import Diff Preview** (`+N new mods`, `~N updated bundles/hashes`, `=N unchanged`, `!N missing files on disk`, and preset tag changes) before writing changes into `admin_catalog.json`.

### Pre-Publish Validation, Atomic Sync Guarantee, Unshared Archiving & Dry-Run Diff

`fallout76_mods_versions.json` and the actual files inside the shared Proton Drive folder **must never get out of sync**, unshared mods **must neither appear in `fallout76_mods_versions.json` nor remain exposed inside the shared folder**, and conflicting filenames **must never be published**.

* **Cross-Mod Filename Collision Check (Hard Publish Gate):** Before running a sync or generating `fallout76_mods_versions.json`, scan all `shared: true` mods and verify that no two mods claim the same destination `filename` or remote `path` (**case-insensitively**, preventing both cross-mod orphan deletion bugs and Windows NTFS case collisions). If a collision exists, **block publishing** and highlight the conflicting mod IDs and filenames in the UI so the maintainer can resolve them.

* **Dry-Run Diff View:** Before executing a sync, display a clear summary (`+N new`, `~N replaced (hash changed)`, `-> N moved to private archive`, `<- N restored from private archive`, plus catalog backup destination) along with total upload size so the maintainer can catch mistakes before they go live.

* **Transactional Sync Pipeline (Blobs & Moves First, Filtered Manifest & Catalog Backup Last):**

  1. **Run Collision Validation:** Abort immediately if any case-insensitive cross-mod filename/path collision is detected among shared mods.

  2. **Archive Newly Unshared Mods:** For any mod toggled to `shared: false` whose files currently exist in the shared Proton Drive root folder, move those files via `ProtonBackend::move_file` into `/my-files/Fallout76_Private_Archive/` so they stay backed up in Drive without being publicly accessible via the shared folder URL.

  3. **Restore Re-Shared Mods:** If a previously archived mod is toggled back to `shared: true` and its remote hash still matches local, move it back from `/my-files/Fallout76_Private_Archive/` into the shared root folder (otherwise upload the updated local file).

  4. **Upload New/Modified Shared Blobs (Replace Mode):** Upload all selected new or hash-changed files for **shared** mods (including all bundled files like `.ba2` + `.json`) into the shared Proton Drive root folder using `--file-conflict-strategy replace` to prevent version-history quota bloat.

  5. **Verify Bundle Completion:** Confirm upload/move success for every file in each mod bundle. If any file in a bundle fails, abort updating that mod's entry in the manifest and report the error clearly.

  6. **Publish Filtered Manifest Last:** Filter `admin_catalog.json` to **exclude** all `shared: false` entries, generate `fallout76_mods_versions.json` with verified hashes, relative `path`s, exact `size_bytes`, and `update_policy` values, and upload it to the shared root folder (using `--file-conflict-strategy replace`) as the final public step.

  7. **Backup `admin_catalog.json` Privately:** Upload the updated `admin_catalog.json` to the user's configured private Proton Drive backup path (verified to be outside the shared root).

### Built-in Manifest Editor

Provide full CRUD management for `admin_catalog.json` (which compiles down to `fallout76_mods_versions.json` on publish):

* **Add / Modify / Remove** mod entries (as well as batch import from `b_for_brahmin_export.json`).

* **Bundle Management:** Group multiple files (e.g., `named.ba2` + `namedconfig.json`) under a single mod entry and set each file's `update_policy` (`overwrite` vs. `install_if_missing`, auto-defaulting `.ba2` to `overwrite` and `.json`/`.ini` to `install_if_missing`). Inline warning if a newly added file collides (case-insensitively) with a file owned by another active mod.

* **Metadata Fields:** Mod name, version, `nexusmods.com` URL, preset tags (`Current Rotation`, `No NSFW`), optional `requires` list, and a **Shared (`true`/`false`)** toggle (when `false`, the mod stays in `admin_catalog.json`, is omitted from `fallout76_mods_versions.json`, and its files are moved out of the shared folder into `/my-files/Fallout76_Private_Archive/` on sync).

* **Settings Panel:** Configure the shared Proton Drive root path, the private archive folder path, and the **Proton Drive backup path for `admin_catalog.json`** (with Restore from Drive action).

* **Maintenance Actions:** `Rescan` (re-hash and re-size local directory against catalog) and `Rebuild` (regenerate catalog entries from scratch from the local directory while preserving existing metadata, `update_policy`, and `shared` flags where filenames match).

### About & App-Family Publisher Page

* The native About view shows version, resident memory, platform, catalog and mod paths, the public Drive folder, and upload-list count. Live transfer speed is planned.

* Include an **App Publisher** section on this page to upload other applications in the B-for-Brahmin family (Linux & Windows binaries, using `--file-conflict-strategy replace`) to the shared Proton Drive folder and update the `apps` array in `fallout76_mods_versions.json` for the Client App.

## 6. Implementation phases

| Phase | Status at 0.22.0 |
| --- | --- |
| 0. Proton Drive spike | Probe implemented. Live anonymous listing, verified downloads, content-addressed replacement, Trash cleanup, rollback, replace-upload storage use, and moves between the public and private folders passed. |
| 1. Shared core and assets | Schemas, backend abstraction, validation, streaming hashes, export merge, directory detection, and shared assets are available. The downloader uses the installed-state schema; the queue schema backs the interrupted-install record. |
| 2. Linux publisher | Native GUI, TUI, and CLI support catalog management, saved-profile import, publishing with preview, content-addressed replacement, unpublishing, unreferenced-file cleanup, rollback, private backup and restore, and app publishing from the CLI. App editing in the GUI and TUI remains open. |
| 3. Linux and Windows downloader | Native GUI, TUI, and CLI support browsing, refresh, verified single-bundle installation, progress, retries, cancellation, restart recovery, installed-state tracking with update cleanup, uninstalling, a saved download queue, a cached catalog, and app downloads. Self-update and the planned Tauri workflow remain open. |
| 4. End-to-end verification | Local profile round trip and earlier live download and private backup checks passed. Continue live publisher, interactive desktop, and packaging QA. |


1. **Phase 0 (Proton Drive Spike):** Initialize the Cargo workspace (`brahmin-core`) and prepare the probe. Phase 4 QA verifies: (a) opening a real public shared Proton Drive folder URL (`https://drive.proton.me/urls/<token>#<key>`) with zero login via `proton-drive-rs` (`ProtonDrivePublicLinkClient`) and stream-downloading a subfile by relative `path` with `x-pm-appversion: external-drive-brahmin@{version}`; (b) running `proton-drive filesystem upload --folder-conflict-strategy merge --file-conflict-strategy replace --json` and moving files between the shared root and `/my-files/Fallout76_Private_Archive/`.

2. **Phase 1 (`brahmin-core` & Shared Assets):** Implement the `ProtonBackend` trait, `fallout76_mods_versions.json` / `admin_catalog.json` / `b_for_brahmin_export.json` / `installed_mods.json` / `download_queue.json` serde schemas, streaming SHA-256 hasher, case-insensitive collision checker, B-for-Brahmin export validator + non-destructive catalog merger, B-for-Brahmin path detection logic, and the shared embedded two-headed Brahmin loading screen component/animation (reusing existing B-for-Brahmin theme assets).

3. **Phase 2 (`brahmin-admin` — Linux):** Build the Linux Admin App with the startup two-headed Brahmin loading screen, `admin_catalog.json` store with configurable private Proton Drive backup + restore (and public-path leak guardrail), **B-for-Brahmin JSON Importer** (with validation, `SeventySix*.ba2` filtering, non-destructive merge, optional profile-to-preset mapping, and Import Diff Preview), scanner/sizer, hash-diff engine, cross-mod case-insensitive collision validator, Dry-Run Diff view, atomic `ProtonBackend` CLI syncer (`--file-conflict-strategy replace`, archive unshared files, upload shared blobs first, publish filtered `fallout76_mods_versions.json` last, backup `admin_catalog.json`), manifest CRUD editor, About/App-Publisher page, and (if GUI) single-instance lock + system tray with Linux fallback and completion notification.

4. **Phase 3 (`brahmin-client` — Linux & Windows Tauri v2):** Build the single-binary Tauri v2 client with the startup two-headed Brahmin loading screen, reused B-for-Brahmin themes (animated cows + theme switcher), `tauri-plugin-single-instance`, silent auto-detect + first-run bootstrap, Catalog/Downloads/Settings/About views, pre-flight disk space checks, same-volume `.staging/` streaming hash-verified install pipeline, `install_if_missing` config preservation + Reset Config button, persistent resumable queue, reference-counted `installed_mods.json` orphan cleanup, global token-bucket speed limiter + concurrency limits (default unlimited speed, 2–3 concurrent, max 6, exponential backoff), Windows `.new.exe`/`.old.exe` self-update swap + external update check, system tray background mode (with Wayland/GNOME fallback), and completion modal/desktop notification.

5. **Phase 4 (End-to-End Verification):** Run the deferred live Proton Drive checks documented under Phase 0 and in [Proton Drive QA](docs/qa.md). Verify the two-headed Brahmin loading screen on cold launch for both apps (looking around while loading, snapping forward to stare at the user once ready, skipping on tray restore); import a real `b_for_brahmin_export.json` snapshot (verifying `SeventySix*.ba2` exclusion, `config` -> `install_if_missing` auto-mapping, preservation of existing `shared: false` flags and manual Nexus URLs on re-import, and Import Diff Preview accuracy); upload a multi-file mod (`named.ba2` + `namedconfig.json` with `install_if_missing`) and a B-for-Brahmin app; verify overwriting a `.ba2` uses replace mode without creating quota-bloating revisions; verify colliding filenames across two mods block publishing; verify toggling a mod to `shared: false` omits it from `fallout76_mods_versions.json` and moves it to `/my-files/Fallout76_Private_Archive/`; verify `admin_catalog.json` backs up to the configured private Drive path and restores cleanly; test low-disk-space pre-flight blocking, queue resume after restart, user-edited config preservation, reference-counted orphan cleanup, single-instance tray refocusing (launching a second binary focuses the hidden window and exits), Windows self-update swap, and completion notifications on both Linux and Windows.
