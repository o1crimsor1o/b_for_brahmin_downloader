# B-for-Brahmin Downloader

Current workspace version **0.2.0**.

B-for-Brahmin Downloader distributes Fallout 76 mods and B-for-Brahmin apps through
a Proton Drive share. The current workspace contains the public-share probe and
a shared Rust library for manifest validation, streaming checksums, catalog
import previews, downloader state, directory detection, and startup assets.
The Linux publisher has a CLI, terminal UI, and desktop GUI. It supports
catalog import, extra-file selection and sharing, initial publishing, and private
backup and restore. The Linux and Windows downloader is planned. There is
no Windows client build yet.

## Build with Make

Run GNU Make from the repository root with stable Rust 1.96 or newer.

| Command | Build | Output |
| --- | --- | --- |
| `make linux` | Linux admin with CLI, TUI, and GUI, plus the Linux client when available | `target/release/` |
| `make linux-tui` | Linux admin with CLI and TUI | `target/linux-tui/release/brahmin-admin` |
| `make linux-gui` | Linux admin with CLI and GUI | `target/linux-gui/release/brahmin-admin` |
| `make windows` | Windows client | `target/x86_64-pc-windows-msvc/release/brahmin-client.exe` |
| `make all` | Linux admin and Linux and Windows clients | The platform output directories above |

The client targets require the planned `brahmin-client` crate. Until it is
added, `make linux` builds the admin and reports the missing client, and
`make all` and `make windows` report the missing crate as a build error.

The Windows target uses `cargo xwin` from Linux and defaults to
`x86_64-pc-windows-msvc`. On a Windows host with the MSVC toolchain, use
`make windows WINDOWS_CARGO=cargo` in a POSIX-compatible Make environment.
The administrator is a Linux application. Set `TARGET_DIR` to change the
artifact directory.

## Local development

Install Rust 1.96 or newer with Cargo, rustfmt, and Clippy. From the repository root:

```sh
cargo build --workspace --locked
cargo test --workspace --locked
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo audit
cargo update --dry-run --verbose
cargo run --locked -p brahmin-core --bin proton-spike -- --help
```

## Project documentation

- [Shared core](docs/core.md) describes manifest validation and catalog imports.
- [Linux publisher](docs/publisher.md) covers Drive folder setup, catalog imports, extra-file sharing, backup, and restore.
- [Proton Drive QA](docs/qa.md) covers live public downloads, authenticated publisher operations, and recorded QA results.
- [Code and dependency review](docs/review.md) records publisher risks, RustSec advisories, and upgrade candidates.
- [Implementation plan](plan.md) defines the data contracts, architecture, and remaining milestones.

Use the `development` branch and commit each completed milestone there. Bump
the shared workspace version for each milestone or patch. Run
`brahmin-admin --version` or `proton-spike --version` to check a built binary.
