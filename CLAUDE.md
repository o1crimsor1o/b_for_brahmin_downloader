# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

`AGENTS.md` holds the repository conventions (style, testing, commit and versioning rules) and applies here too. `plan.md` is the source of truth for data contracts and milestones; `docs/*.md` describe each component's user-facing behavior.

## Commands

Rust 1.96+, edition 2024. Run from the repository root.

```sh
cargo build --workspace --locked
cargo test --workspace --locked
cargo test -p brahmin-core rejects_case_insensitive    # single test by name filter
cargo test -p brahmin-admin --no-default-features --features tui   # one UI variant
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo run --locked -p brahmin-core --bin proton-spike -- --help
```

`make linux` builds the admin and client twice, once with `--features tui` (`target/linux-tui/`) and once with `--features gui` (`target/linux-gui/`). `make windows` cross-compiles only the client via `cargo xwin`. `make deb`/`rpm`/`aur` run `packaging/build-package.sh`, which builds the committed HEAD in a clean copy under `dist/build/` and refuses a `debian/changelog` or spec version that differs from the workspace version; bump those with the workspace version. Code gated on `gui`/`tui` must compile with each feature alone, so check both `--no-default-features --features tui` and `--features gui` after touching feature-gated code; the default (both features) build hides gating mistakes.

## Versioning

Every milestone or patch bumps `workspace.package.version` in the root `Cargo.toml`; update the three local package versions in `Cargo.lock`, the version line in `README.md`, both man pages, `debian/changelog`, `packaging/rpm/b-for-brahmin-downloader.spec` and `packaging/arch/PKGBUILD` to match. Minor bump for features, patch bump for fixes. Work happens on `development`.

## Architecture

Three crates share one version:

- **brahmin-core** – the contracts and pure logic both apps depend on.
  - `manifest`: the public `fallout76_mods_versions.json` (`MANIFEST_FILENAME`). Always call `Manifest::validate` before using entries; it enforces path safety (Windows device names, case-insensitive filename collisions, file-vs-directory conflicts) and preset membership.
  - `catalog`: the private `AdminCatalog` (`admin_catalog.json`, never published) and `BrahminExport` import previews/profile staging from B-for-Brahmin exports. Imports are non-destructive merges that return a candidate catalog rather than mutating the current one.
  - `backend::ProtonBackend`: the only abstraction for Proton Drive I/O. `PublicLinkBackend` (via `proton-drive-rs`/`proton-sdk`, pinned to `=0.14.0`) does public listing and streamed downloads; upload/move default to `bail!`.
  - `integrity`: streaming SHA-256 (`HashingWriter`, `hash_reader`) used to verify downloads before they replace anything.
  - `client_state`, `detection`, `share_settings`, `startup`: downloader state files, B-for-Brahmin mod directory detection, Viewer-link/password parsing, embedded startup assets.
  - `palette`: the Brahmin family colors shared with the bot, mod manager, and Item Search (rules in `docs/core.md`).
  - `presentation` (only with `gui` or `tui`): the shared look (`gui_style`, `gui_brand`, `gui_heading`, `tui_box`, `tui_selected`), the walking-Brahmin status bar, About info, and the Settings form used by both apps. `build.rs` injects `BRAHMIN_BUILD_*` env vars (target, profile, compiler, git revision) for the About screens.
- **brahmin-admin** (Linux only) – the publisher. `main.rs` is a CLI dispatcher; with no args or exactly two path args it launches the interface its build features select. `drive::CliBackend` implements `ProtonBackend` uploads/moves by shelling out to the authenticated `proton-drive` CLI (must be on `PATH` and logged in) and verifies node ownership/sharing before writes; reads still go through the public link. `publish` → `plan` (diff against the published manifest) → `snapshot` (verified local file snapshot) form the publish pipeline. `apps` fills the private catalog's B-for-Brahmin app builds (`app-set`/`app-unshare`), which `plan` publishes under `apps/<sha256>/`. `sharing.rs` holds the TUI and GUI publisher apps; `presets`, `remote`, `profile_import`, `nexus_search`, and `setup` are interface-only modules.
- **brahmin-client** (Linux + Windows) – the downloader. `download.rs` runs the verified download pipeline and keeps `.staging/installed_mods.json` (updates remove files a new version dropped; `uninstall` removes a mod, keeping changed or shared files); `apps.rs` saves app builds into the apps folder; `cache.rs` keeps the last catalog per link; `interface.rs` holds the shared `Browser` model (mods and apps tabs, saved download queue) with `interface/gui.rs` (eframe) and `interface/tui.rs` (ratatui) as thin front ends.

Key constraints from `plan.md`:

- Proton API requests use the `x-pm-appversion: external-drive-brahmin@{version}` header; the `external-drive-` prefix is required.
- No Proton branding in the UI and no background polling of Proton Drive. Catalog refresh is manual.
- Uploads use the `replace` conflict strategy.
- Only the public folder is shared. `admin_catalog.json` and unshared mods go to the private archive folder through `backup`/`restore`.
- CLI publishing reads `BRAHMIN_SHARE_URL` (the full Viewer link including the `#` fragment) and optional `BRAHMIN_SHARE_PASSWORD`. The GUI and TUI take these from Settings. `NEXUS_MODS_API_KEY` is optional.

Live Proton Drive verification is manual and documented in `docs/qa.md`. Unit tests are inline `#[cfg(test)] mod tests` blocks, and there are no `tests/` directories yet.
