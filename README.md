# B-for-Brahmin Downloader

B-for-Brahmin Downloader distributes Fallout 76 mods and B-for-Brahmin apps through
a Proton Drive share. The current workspace contains the public-share probe and
a shared Rust library for manifest validation, streaming checksums, catalog
import previews, downloader state, directory detection, and startup assets.
The Linux publisher has a CLI, terminal UI, and desktop GUI. It supports
catalog import, extra-file selection and sharing, initial publishing, and private
backup and restore. The Linux/Windows downloader is planned.

## Local development

Install Rust 1.96 or newer with Cargo, rustfmt, and Clippy. From the repository root:

```sh
cargo build --workspace --locked
cargo test --workspace --locked
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo run --locked -p brahmin-core --bin proton-spike -- --help
```

## Project documentation

- [Shared core](docs/core.md) describes manifest validation and catalog imports.
- [Linux publisher](docs/publisher.md) covers Drive folder setup, catalog imports, extra-file sharing, backup, and restore.
- [Proton Drive QA](docs/qa.md) covers live public downloads and authenticated publisher operations. These checks are deferred to Phase 4.
- [Implementation plan](plan.md) defines the data contracts, architecture, and remaining milestones.

Use the `development` branch and commit each completed milestone there.
