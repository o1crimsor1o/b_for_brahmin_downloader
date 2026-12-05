# Repository Guidelines

## Project Structure & Module Organization

The root Cargo workspace contains `brahmin-core`, its Phase 0 CLI at `brahmin-core/src/bin/proton-spike.rs`, the Linux publisher `brahmin-admin`, and the Linux/Windows downloader `brahmin-client`. Read `plan.md` for the implementation phases and `docs/qa.md` for the live verification steps.

The Cargo workspace has three members:

- `brahmin-core` owns shared JSON schemas, streaming SHA-256 verification, filename collision checks, catalog imports, and the `ProtonBackend` trait.
- `brahmin-client` is the Linux and Windows downloader. Its GUI executables are available on Linux and Windows. The GUI binaries also expose CLI commands. The Tauri workflow is planned. It reads the public Proton Drive share and bundles the reused B-for-Brahmin themes and Brahmin artwork.
- `brahmin-admin` is the Linux publisher. It manages the private catalog and uses the authenticated Proton Drive CLI for uploads and moves.

## Build, Test, and Development Commands

Use Rust 1.96 or newer. The Proton Drive verification results are in `docs/qa.md`. Run these commands from the repository root:

- `cargo build --workspace` compiles the workspace on the current platform.
- `cargo test --workspace` runs the Rust test suite.
- `cargo fmt --all -- --check` checks formatting. Run `cargo fmt --all` to apply it.
- `cargo clippy --workspace --all-targets` lints workspace targets.

Run `make linux` for the Linux GUI apps, `make windows` for the
Windows downloader GUI, and `make install` for the two Linux GUI binaries. Run
`cargo run -p brahmin-core --bin proton-spike -- --help` for the Phase 0 CLI.

## Coding Style & Naming Conventions

Use rustfmt with four-space indentation, `snake_case` for Rust modules and functions, and `UpperCamelCase` for types and traits. Preserve the JSON field names in `plan.md`. Keep Proton Drive operations behind `ProtonBackend` and drive the client catalog from `fallout76_mods_versions.json`.

## Testing Guidelines

Use Rust's built-in test framework. Put unit tests alongside the code and integration tests in each crate's `tests/` directory. Name tests for the behavior they verify, such as `rejects_case_insensitive_filename_collisions`. Prioritize manifest validation, multi-file downloads, and preservation of user-edited configs. Use dummy data in committed fixtures. No coverage threshold is defined.

## Commit & Pull Request Guidelines

Work on `development` and commit after each completed milestone. Bump `workspace.package.version` in the root `Cargo.toml` for every milestone or patch and update the local package versions in `Cargo.lock`. Use a minor bump for a feature milestone and a patch bump for a fix. Use short, imperative subjects. In pull requests, summarize the behavior changed, list verification commands and results, link relevant issues, and include screenshots for visible UI changes.
