# Repository Guidelines

## Project Structure & Module Organization

The root Cargo workspace contains `brahmin-core`, its Phase 0 CLI at `brahmin-core/src/bin/proton-spike.rs`, the Linux publisher `brahmin-admin`, and the Windows downloader `brahmin-client`. Read `plan.md` for the implementation phases and `docs/qa.md` for the live verification steps.

The Cargo workspace has three members:

- `brahmin-core` owns shared JSON schemas, streaming SHA-256 verification, filename collision checks, catalog imports, and the `ProtonBackend` trait.
- `brahmin-client` ships as the Windows Downloader GUI and as the pack installer built for one pack. Its shared install code can be tested on Linux. The Tauri workflow is planned. It reads the public Proton Drive share and bundles the reused B-for-Brahmin themes and Brahmin artwork.
- `brahmin-admin` is the Linux publisher. It manages the private catalog and uses the authenticated Proton Drive CLI for uploads and moves. It also signs and publishes mod packs and builds their Windows installers.

## Build, Test, and Development Commands

Use Rust 1.96 or newer. The Proton Drive verification results are in `docs/qa.md`. Run these commands from the repository root:

- `cargo build --workspace` compiles the workspace on the current platform.
- `cargo test --workspace` runs the Rust test suite.
- `cargo fmt --all -- --check` checks formatting. Run `cargo fmt --all` to apply it.
- `cargo clippy --workspace --all-targets --locked -- -D warnings` lints workspace targets.
- `cargo doc --workspace --no-deps --document-private-items` builds the API documentation.

Run `make linux` for the Linux Publisher GUI, `make windows` for the
Windows Downloader GUI, and `make install` to install Publisher on Linux. Run
`cargo run -p brahmin-core --bin proton-spike -- --help` for the Phase 0 CLI.

## Coding Style & Naming Conventions

Use rustfmt with four-space indentation, `snake_case` for Rust modules and functions, and `UpperCamelCase` for types and traits. Preserve the JSON field names in `plan.md`. Keep Proton Drive operations behind `ProtonBackend` and drive the client catalog from `fallout76_mods_versions.json`.

## Documentation

Code is fully documented. A reader should understand any module, type, or function from its documentation alone.

- Start each file with a header (`//!` in Rust) that says what it is responsible for, how it fits in, and what to know before editing it.
- Document every item, public and private, including struct fields, enum variants, and constants. Start with one sentence, then add parameters, return values, units, side effects, and ordering rules where the names don't make them clear.
- Add `# Errors` to every function that returns a `Result`, and `# Panics` where it can panic.
- Give each test one line that states the behavior or regression it guards.
- Use inline comments for the reason behind a decision, not for what the code does. Delete commented-out code.
- Change the documentation in the same edit as the behavior. That includes the in-app Help, `README.md`, `docs/`, and `man/`.

To find missing documentation, run:

```sh
cargo clippy --workspace --all-targets --locked -- -W missing_docs -W clippy::missing_docs_in_private_items -W clippy::missing_errors_doc -W clippy::missing_panics_doc
```

## Testing Guidelines

Use Rust's built-in test framework. Put unit tests alongside the code. There are no integration tests yet. They would go in each crate's `tests/` directory. Name tests for the behavior they verify, such as `rejects_case_insensitive_filename_collisions`. Prioritize manifest validation, multi-file downloads, and preservation of user-edited configs. Use dummy data in committed fixtures. No coverage threshold is defined.

## Commit & Pull Request Guidelines

Work on `development` and commit after each completed milestone. Bump `workspace.package.version` in the root `Cargo.toml` for every milestone or patch and update the local package versions in `Cargo.lock`, the version line in `README.md`, both man pages, `debian/changelog`, the RPM spec, and the `PKGBUILD`. Use a minor bump for a feature milestone and a patch bump for a fix. After the pull request to `main` is merged, put an annotated `vX.Y.Z` tag on the merge commit and push it. Use short, imperative subjects. In pull requests, summarize the behavior changed, list verification commands and results, link relevant issues, and include screenshots for visible UI changes.
