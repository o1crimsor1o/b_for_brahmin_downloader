# Shared Rust core

This page is for people working on the apps. Every module and item also has rustdoc. Run `cargo doc --workspace --no-deps --document-private-items --open` to read it. The shared code reads the list of files, checks downloads, and keeps track of what was installed. If you just want to install a pack, use the [player guide](mod-packs.md#install-or-update-a-pack).

## Published manifest

The client reads `fallout76_mods_versions.json` from the root of the public
Proton Drive share. Use the version 1 field names and bundle structure in the
[manifest contract](../plan.md#2a-published-client-manifest-fallout76_mods_versionsjson).

Deserialize the manifest and call `Manifest::validate` before using its file
entries. Validation checks schema version, entry IDs, bundle presence, file
paths, and SHA-256 syntax. Across mod bundles, local filenames must be unique
case-insensitively and a file cannot occupy another file's parent directory.
Path validation rejects Windows device names, including the console devices
`CONIN$` and `CONOUT$`. Each bundle file carries its own size, expected hash,
and update policy.

A public preset can provide ordered `mod_ids`. Validation rejects duplicate
or unknown mod IDs in that list. Presets without explicit membership use
the existing mod tags or built-in filters. The publisher stamps
`last_updated`, and the client's manual refresh compares that value and
the manifest contents with the currently loaded catalog.

`integrity::hash_reader` computes a SHA-256 digest and byte count in one pass.
`integrity::HashingWriter` hashes bytes as they are written. The Phase 0 probe
uses it to verify the temporary output before saving to the requested path.

## Private catalog and imports

`AdminCatalog` stores one record per mod. Optional `mod_lists` reference those
records by stable ID. The publisher copies list labels and eligible mod IDs
into the public presets. List descriptions and maintainer notes stay private.

`BrahminExport::preview_import` accepts a version 1 B for Brahmin export, the
current private catalog, and an optional local override for the export's mods
root. It returns a candidate catalog plus added, updated, and unchanged mod IDs,
missing files, filtered Bethesda archives, and filename-based match suggestions.
The preview reads local files and leaves the current catalog untouched.
Files are hashed on a few threads through `parallel::try_map`. Disabled mods
that the catalog does not have are listed in `skipped_disabled` and not read.

Existing entries match by stable mod ID or a unique name and destination match. Re-import preserves existing share
flags and file-level upload and update policies. Missing optional metadata
preserves catalog values, and an import never clears an `nsfw` mark. Existing files remain in the candidate when absent
from the export, unless they are gone from disk too. Those are listed in
`dropped_files`. Nothing is dropped while an export file is
missing or when the export has no files to check. For new files, explicit config entries
default to `install_if_missing` and unspecified kinds use the `.json` and `.ini`
extensions as a fallback.

The publisher checks missing files, match suggestions, and shared destinations
before saving an import. `BrahminExport::stage_profile` adds or updates a preset
using the enabled mods and their exported load order. An export file's optional
`destination` controls the install path. When it differs from the library path,
the private catalog records that library path as `source`.
Keep `admin_catalog.json` private because it includes unshared entries.

## Proton Drive transport

`backend::ProtonBackend` defines public listing and streamed downloads plus
publisher upload and move operations. The probe exercises `PublicLinkBackend`
for public reads. A download caller can supply a per-write rate limiter and
wrap its destination in `HashingWriter` for integrity checking. The
authenticated implementation is `CliBackend` in `brahmin-admin/src/drive.rs`,
which runs the `proton-drive` CLI.

## Mod packs

`pack` defines the curated pack: `PackManifest`, its files, and the archive
lists for the game's INI. `PackManifest::validate` checks paths and hashes
before anything is installed, and `select` returns the manifest for the chosen
optional mods. `release` defines the signed `current.json` record. It holds the
pack ID, a publication number that only goes up, and the path and hash of the
manifest. Verify the signature before using any field. `size` formats byte
counts for both apps.

A rollback gets a higher publication number and points to an older version.
Installers can therefore refuse every record with a lower number than they have
already seen.

## Local downloader state

`client_state` defines the versioned `installed_mods.json` and
`download_queue.json` formats. Installed entries record the mod version and
each installed file's name, SHA-256, size, and update policy.
`InstalledMods::state` compares an entry with the published mod (Installed or
Update available, ignoring changed `install_if_missing` configs). Before
deleting a file, use `InstalledMods::referenced_by_other_mod` to check
case-insensitive ownership. Queue entries record the file metadata and
distinguish pending, verified staging files, and preserved local configs. The
downloader writes both files atomically in `.staging/`.

`QueuedMods` (`queued_mods.json`) holds the downloader's queue of mod IDs.
`InstalledApps` (`.brahmin-apps.json` in the apps folder) records saved app
builds; `InstalledApps::state` compares one with the published build for a
`Platform` (`Platform::current()` for this build, `App::build` to pick it).
`detection` also provides `default_apps_directory` and
`downloader_cache_directory`.

The private catalog's `apps` map holds B for Brahmin family apps: name,
version, optional `https` URL, whether it is shared, and one build per
platform with its canonical local path, SHA-256, and size. Once it has an
entry, it decides the published `apps`; a catalog without apps keeps the
previously published list.

`detection::detect_mod_directory` uses the same platform data directory as
B for Brahmin. It reads `state.json` for the configured `library_dir` and
defaults to `f76manager-mods` beside the state file. A missing state file
returns no detected installation. Read and parse errors remain visible to
the caller.

## Startup assets

These are for the planned Tauri apps. The current native apps do not load them.
The shared WebView component and B for Brahmin theme palettes are in
`brahmin-core/assets` and embedded in `startup::COMPONENT_JS` and
`startup::THEMES_CSS`. The assets are self-contained.

On a cold launch, load `themes.css` and `startup.mjs`, then mount one
`<brahmin-startup>` element. Set the element's `status` property during
initialization. Register a `startup-complete` event listener before calling
`ready()` to reveal the main screen when the transition ends. The component
supports reduced motion and lets users continue once startup is ready.
Mount a fresh element for each cold launch. Tray restore should reuse the
existing main screen.

The window icon and title-band logo are the shared family badge exported by
`b_for_brahmin_branding`. `startup::GUI_LOGO_RGBA` embeds it as a 256×256
RGBA image. On Windows, `brahmin-client/build.rs` embeds
`brahmin-client/assets/brahmin-client.ico`, the badge with the Downloader's
download glyph, as the EXE icon. The build fails rather than ship an EXE
without it.

## Brahmin family look

All B for Brahmin apps share one look. B for Brahmin Bot's `src/theme.py` is
the reference. `brahmin_core::palette` holds its colors, and `themes.css`
uses them as the default `brahmin` theme. The rules:

- Every group is a titled box: a header strip with an accent edge and an
  uppercase title. Use `presentation::gui_heading`.
- Box and field outlines use `palette::BOX`, at least 3:1 against every
  surface they sit on. `palette::LINE` is only for thin rules inside a box.
- Selection is the accent bar with ink text.
- Body text is at least 7:1 and secondary text at least 4.5:1. Desktop body
  text is 17 px. `presentation::gui_style` applies the palette, outlines, and
  text sizes, and `gui_brand` draws the title band.

The palette's unit test enforces the contrast ratios. The bot's `tools/check.py` runs `tools/family_palette.py`, which fails when
this copy, `themes.css`, or another app's copy drifts from `theme.py`. Change
the palette there first.

## Native status bar and About

The optional `gui` feature exposes the shared `presentation`
module. It renders the full-width status bar with the eight-frame walking
sprite reused from the B for Brahmin mod manager. Each app supplies its
current status and catalog details. The shared About view supplies build
identity, resident memory from Linux or Windows, and project credits.
The core build script captures the target triple, Cargo build profile, Rust
compiler, and Git revision and commit date when Git metadata is available.

`share_settings::ShareAccess` validates full Viewer links and redacts the
configured link, token, fragment, and separate password from diagnostics.
The shared native Settings form masks the separate share password and applies
changes in memory. The publisher displays the Viewer link in its form.
The Error log retains the latest 30 operation failures with UTC
times and error chains for the current session.
