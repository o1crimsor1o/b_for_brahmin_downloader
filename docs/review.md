# Code and dependency review

This is a record of an earlier code review. The dated findings below describe the code at the time. For the latest findings, see the [security check](security-audit.md). For current release checks, see the [test checklist](qa.md).

Reviewed on 2026-11-30. The review covered the Linux publisher, the Proton Drive
public-link probe, the shared manifest and catalog code, and the workspace
lockfile. The desktop downloader is still planned. The 0.3.0 client CLI was
added after the original code review. Its lockfile scan reported the same
advisories and warning.

## Original code findings

1. **High · Publisher writes can target a different folder from the one it checked.**
   The publisher checks the Viewer link and uses a separately supplied
   authenticated path for uploads. A mismatch can upload or replace a file in
   the wrong folder before the public checksum fails. Bind the two endpoints
   to the same folder identity before permitting any upload.
   [Publisher code](../brahmin-admin/src/publish.rs#L68)
2. **High · Local file contents can change between validation and upload.**
   The publisher hashes a source, then invokes the CLI later using a filesystem
   path. A concurrent edit or path swap can make different bytes public before
   the read-back check detects the change. Upload a stable, privately staged
   copy and verify its hash before handing it to the CLI.
   [Bundle upload](../brahmin-admin/src/publish.rs#L83) ·
   [Standalone upload](../brahmin-admin/src/publish.rs#L152)
3. **High · The backup guard cannot verify that its destination is private.**
   It compares the destination with the supplied public root text. An incorrect
   root or another shared folder can still expose the private catalog. Verify
   the destination's sharing state, including inherited access, before writing.
   [Backup guard](../brahmin-admin/src/backup.rs#L51)
4. **Medium · Each download opens the link and enumerates the full share.**
   Publish verification repeats that work per file. As the share grows, a
   large bundle can generate enough repeated network work to cause throttling
   or timeouts. Resolve paths through one bounded session per operation and
   update or refresh its index after writes.
   [Public Drive backend](../brahmin-core/src/backend.rs#L121)

## Application fixes in 0.2.0

- Public publishing compares the Viewer folder ID with authenticated metadata
  and uses the verified ID in the upload path.
- Bundle and standalone uploads use temporary copies whose lengths and hashes
  match the catalog. Backup, restore, and upload staging directories are
  owner-only on Linux.
- Backup checks authenticated sharing flags on the destination's ancestor
  folders and any existing backup file. The check is a preflight and assumes
  permissions stay stable during the upload.
- Per-file downloads resolve only the folders on the requested path. A full
  share walk is used for explicit listing. Each call still starts its own
  public-link session.

## Follow-up review in 0.17.1

Reviewed on 2026-12-01 against 0.17.0, covering the downloader, saved-profile
import, Nexus Mods search, remote trash, and the publisher's Drive CLI calls.
Manifest path validation, symlink and reparse-point checks, staged downloads,
private catalog permissions, and terminal text sanitization held up.

1. **Medium · Fixed · Upload snapshots were staged in the system temp
   directory.** On systems where `/tmp` is RAM-backed, a multi-gigabyte
   archive could exhaust memory or fail mid-copy. Snapshots now stage in an
   owner-only directory under the user cache, for example
   `~/.cache/brahmin-admin`. Backup and restore staging is unchanged.
2. **Low · Fixed · Folder names reached `proton-drive create-folder` as bare
   arguments.** A catalog filename with a folder starting with `-` could be
   parsed as a CLI option. The publisher now rejects such public folder names
   before running the CLI.
3. **Low · Fixed in 0.20.0 · Redaction matched only the literal link, token,
   fragment, and password.** The Error log now also hides percent-encoded
   copies, any run of 8 or more characters copied from the token, fragment, or
   password, and the path after `/urls/` in any Proton Drive link.
4. **Resolved in 0.18.0 · Bundle installs were not recoverable.** If a rename
   failed after earlier files were installed, the bundle was left partly
   updated. The downloader now records the install before moving files and
   finishes it from the verified copies on the next run.

## RustSec results

A refreshed `cargo audit` scanned 661 locked dependencies and exited with
three vulnerabilities and one unmaintained-package warning. This is a
dependency-level result. Application-level reachability was not established for the timing advisories.
The advisory for `curve25519-dalek 4.1.3` says the affected AVX-512 backend
requires a nightly build. The supported stable-toolchain builds avoid that
backend. [RustSec workaround](https://rustsec.org/advisories/RUSTSEC-2026-0620.html#workaround)

| Package | Locked | Finding | Patched release |
| --- | --- | --- | --- |
| `crypto-bigint` | 0.5.5 | Timing variability · [RUSTSEC-2026-0387](https://rustsec.org/advisories/RUSTSEC-2026-0387.html) | 0.7.6 |
| `curve25519-dalek` | 4.1.3 | Scalar multiplication arithmetic bug in the AVX-512 backend · [RUSTSEC-2026-0620](https://rustsec.org/advisories/RUSTSEC-2026-0620.html) | 5.1.0 |
| `rsa` | 0.9.10 | Marvin timing side channel · [RUSTSEC-2023-0071](https://rustsec.org/advisories/RUSTSEC-2023-0071.html) | 0.10.0 |
| `chrono` | 0.4.45 | Unmaintained · [RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543.html) | None listed |

The crypto dependencies arrive through `pgp 0.21.1` and the Proton crates.
The newer Proton package manifests still declare `pgp ^0.21` and
`chrono ^0.4`. The published `pgp 0.21.1` constraints for RSA and
Curve25519 exclude the advisory fixes. A lockfile refresh alone cannot
resolve the reported crypto findings.

## Library versions

An online `cargo update --dry-run --verbose` proposed a set of compatible
transitive lockfile changes. It also reported newer releases for the exact
Proton pins, the `directories` dependency, and transitive `reqwest`.

| Package | Locked | Candidate reported by Cargo |
| --- | --- | --- |
| `proton-drive-rs` | 0.12.6 | 0.12.11 (0.14.0 adopted in 0.20.0) |
| `proton-sdk` | 0.12.6 | 0.12.11 (0.14.0 adopted in 0.20.0) |
| `directories` | 5.0.1 | 6.0.0 |
| `reqwest` | 0.13.1 | 0.13.5 |

The registry index also listed Proton 0.13.0. Version 0.2.0 keeps the previously reviewed third-party versions. It uses the
already-locked `libc` directly for Linux safe-open flags. Evaluate Proton upgrades as a pair against the live
public-link QA and repeat the audit before treating a version change as a fix.

Version 0.20.0 moves both Proton pins to 0.14.0 after the live QA recorded in
[qa.md](qa.md#0200-live-publishing-on-a-disposable-share). No code changes were
needed. The lockfile still resolves `pgp 0.21.1`, `rsa 0.9.10`,
`curve25519-dalek 4.1.3`, `crypto-bigint 0.5.5`, and `chrono 0.4.45`, so the
advisories above remain open.
