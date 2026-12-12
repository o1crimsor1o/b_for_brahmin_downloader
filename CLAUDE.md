# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

`AGENTS.md` holds the repository conventions (style, documentation, testing, commit and versioning rules) and applies here too. `plan.md` is the source of truth for data contracts and milestones; `docs/*.md` describe each component's user-facing behavior.

## Commands

Rust 1.96+, edition 2024. Run from the repository root.

```sh
cargo build --workspace --locked
cargo test --workspace --locked
cargo test -p brahmin-core rejects_case_insensitive    # single test by name filter
cargo check --workspace --no-default-features   # CLI-only configuration
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo doc --workspace --no-deps --document-private-items
cargo run --locked -p brahmin-core --bin proton-spike -- --help
```

`make linux` builds the Publisher GUI under `target/linux-gui/`. `make windows` cross-compiles only the client via `cargo xwin`. `make windows-pack-installer` builds it with one pack's `BRAHMIN_INSTALLER_*` values built in. `make deb`/`rpm`/`aur` run `packaging/build-package.sh`, which builds the committed HEAD in a clean copy under `dist/build/` and refuses a `debian/changelog` or spec version that differs from the workspace version; bump those with the workspace version. Check both the default build and `--no-default-features` after touching feature-gated code.

## Versioning

Every milestone or patch bumps `workspace.package.version` in the root `Cargo.toml`; update the three local package versions in `Cargo.lock`, the version line in `README.md`, both man pages, `debian/changelog`, `packaging/rpm/b-for-brahmin-downloader.spec` and `packaging/arch/PKGBUILD` to match. Minor bump for features, patch bump for fixes. Work happens on `development`. After the pull request to `main` is merged, put an annotated `vX.Y.Z` tag on the merge commit and push it.

## Architecture

Three crates share one version:

- **brahmin-core** – the contracts and pure logic both apps depend on.
  - `manifest`: the public `fallout76_mods_versions.json` (`MANIFEST_FILENAME`). Always call `Manifest::validate` before using entries; it enforces path safety (Windows device names, case-insensitive filename collisions, file-vs-directory conflicts) and preset membership.
  - `catalog`: the private `AdminCatalog` (`admin_catalog.json`, never published) and `BrahminExport` import previews/profile staging from B-for-Brahmin exports. Imports are non-destructive merges that return a candidate catalog rather than mutating the current one.
  - `backend::ProtonBackend`: the only abstraction for Proton Drive I/O. `PublicLinkBackend` (via `proton-drive-rs`/`proton-sdk`, pinned to `=0.14.0`) does public listing and streamed downloads; upload/move default to `bail!`.
  - `pack`, `release`: the curated pack manifest, and the Ed25519-signed `current.json` record that names it. Publication numbers only go up; a rollback publishes an old version under a new number.
  - `integrity`: streaming SHA-256 (`HashingWriter`, `hash_reader`) used to verify downloads before they replace anything.
  - `client_state`, `detection`, `share_settings`, `startup`: downloader state files, B-for-Brahmin mod directory detection, Viewer-link/password parsing, embedded startup assets.
  - `size`: byte counts for display.
  - `palette`: the Brahmin family colors shared with the bot, mod manager, and Item Search (rules in `docs/core.md`).
  - `presentation` (only with `gui`): the shared look (`gui_style`, `gui_brand`, `gui_heading`), the walking-Brahmin status bar, About info, and the Settings form used by both apps. `build.rs` injects `BRAHMIN_BUILD_*` env vars (target, profile, compiler, git revision) for the About screens.
- **brahmin-admin** (Linux only) – the publisher. `main.rs` is a CLI dispatcher; with no args or exactly two path args it launches the GUI when enabled. `drive::CliBackend` implements `ProtonBackend` uploads/moves by shelling out to the authenticated `proton-drive` CLI (must be on `PATH` and logged in) and verifies node ownership/sharing before writes; reads still go through the public link. `publish` → `plan` (diff against the published manifest) → `snapshot` (verified local file snapshot) form the publish pipeline. `apps` fills the private catalog's B-for-Brahmin app builds (`app-set`/`app-unshare`), which `plan` publishes under `apps/<sha256>/`. `history` saves and rolls back public catalogs, `store` writes the private catalog, `selection` saves which mods and files are shared, `extra` handles standalone files. Packs have their own pipeline: `pack_manifest` (Manager draft to manifest) → `pack_publish` (upload, signed promotion, journal, rollback, cleanup) → `pack_artifacts` (Windows installer builds through `make`), with `pack_recovery` for private backups and `pack_release_gui` for the Mod packs screen. `sharing.rs` holds the GUI publisher app; `presets`, `remote`, `profile_import`, `nexus_search`, and `setup` support its screens.
- **brahmin-client** (Windows distribution) – the downloader and the pack installer. With no arguments it opens the pack installer (`pack_gui`); the mod catalog opens only with `catalog-gui`. `pack_check` verifies the signed release and caches payloads, `pack_install` applies a pack as a recoverable transaction, `pack_config` merges the archive lists into the game's INI, and `storefront` finds Steam and Xbox installs. `window` opens the windows and draws them on the CPU on Windows. `download.rs` runs the verified download pipeline and keeps `.staging/installed_mods.json` (updates remove files a new version dropped; `uninstall` removes a mod, keeping changed or shared files); `apps.rs` saves app builds into the apps folder; `cache.rs` keeps the last catalog per link; `interface.rs` holds the shared `Browser` model (mods and apps tabs, saved download queue) with `interface/gui.rs` as its eframe front end.

Key constraints from `plan.md`:

- Proton API requests use the `x-pm-appversion: external-drive-brahmin@{version}` header; the `external-drive-` prefix is required.
- No Proton branding in the UI and no background polling of Proton Drive. Catalog refresh is manual.
- Uploads use the `replace` conflict strategy.
- Only the public folder is shared. `admin_catalog.json` and unshared mods go to the private archive folder through `backup`/`restore`.
- CLI publishing reads `BRAHMIN_SHARE_URL` (the full Viewer link including the `#` fragment) and optional `BRAHMIN_SHARE_PASSWORD`. The GUI takes these from Settings. `NEXUS_MODS_API_KEY` is optional.

Live Proton Drive verification is manual and documented in `docs/qa.md`. Unit tests are inline `#[cfg(test)] mod tests` blocks, and there are no `tests/` directories yet.
