# Security check for the Brahmin apps

Checked on 2026-12-03. This was a review of the code and the packages the apps use. It did not include a live Windows run, a new Proton publish, or a review of every line of code.

## What changed

| App | Change |
| --- | --- |
| Downloader and Publisher | Error messages hide the Proton Viewer link, its secret parts, and any separate password before showing command-line or pack installer errors. |
| Manager | Archive imports use a private work folder and stop if the external extractor produces a link or a special file. |
| Bot | UniMap setup rejects linked archive files and refuses to write through links in the game's Data folder. It keeps existing player settings. |
| Item Search | The app checks that its settings folder and file are ordinary paths and limits how much it reads. It skips linked or oversized settings files. |
| Branding | The artwork tool checks where each copy goes and replaces it only after the new file is ready. The Pillow version used to build the art is listed in `requirements.txt`. |

The review also checked the paths used to unpack archives and save downloaded files, the commands that open browsers or external tools, and the desktop Item Search restrictions on what its window can access. A basic check of tracked files found no matches for the private-key and access-token patterns checked. That check did not scan Git history or local private files.

## Package checks

The Rust checks used the RustSec advisory database at `9afcb87`. The Python check used pip-audit against the Bot's pinned package list, which includes Pillow 13.0.0.

| App | Result |
| --- | --- |
| Downloader and Publisher | RustSec reports three advisories in the locked cryptography packages and one maintenance warning. See below. |
| Manager | RustSec reports a maintenance warning for `paste`, which comes from the texture decoder. No vulnerability was reported in the locked packages. [RustSec advisory](https://rustsec.org/advisories/RUSTSEC-2024-0436.html) |
| Bot and Branding | pip-audit reported no known vulnerabilities for the tested Python pins, including the Pillow version now listed by Branding. |
| Item Search | RustSec reports a maintenance warning for `chrono` in the lockfile. No vulnerability was reported in the locked packages. [RustSec advisory](https://rustsec.org/advisories/RUSTSEC-2026-0543.html) |

### What is still open in Downloader and Publisher

- **`crypto-bigint 0.5.5` and `rsa 0.9.10`.** RustSec reports timing issues. The fix versions fall outside the ranges used by the current Proton and OpenPGP dependencies. This audit did not establish whether those timing issues can be reached through normal use of these apps. [crypto-bigint advisory](https://rustsec.org/advisories/RUSTSEC-2026-0387.html) · [RSA advisory](https://rustsec.org/advisories/RUSTSEC-2023-0071.html)
- **`curve25519-dalek 4.1.3`.** The advisory covers the AVX-512 implementation, which this version selects only under the affected nightly build conditions. The supported stable Rust build avoids those conditions. The advisory still appears in the lockfile scan. [Curve25519 advisory](https://rustsec.org/advisories/RUSTSEC-2026-0620.html)
- **`chrono 0.4.45`.** RustSec lists the library as unmaintained. It comes through the Proton libraries. [Chrono advisory](https://rustsec.org/advisories/RUSTSEC-2026-0543.html)

The newest published Proton versions checked were already in use. Forcing incompatible cryptography packages into the lockfile would bypass the versions the Proton libraries support, so the existing pins stay in place. Recheck these advisories when the upstream packages adopt the fixes.

For older findings and fixes, see the [earlier code review](review.md). For checks that require real accounts, releases, or game installs, see the [release test checklist](qa.md).
