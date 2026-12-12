# Proton Drive QA

Use this checklist when you're trying a release before sending it to friends. Use a separate Proton Drive folder and a test copy of Fallout 76. The dated notes further down record what was checked on older versions.

## Shared branding QA

- With the branding and app repositories checked out side by side, run `python3 ../b_for_brahmin_branding/tools/build_assets.py --workspace .. --check` from the downloader root.
- Open Publisher on Linux and Downloader on Windows and check the shared pink badge in each title bar and window icon. On Windows, check that Explorer and the taskbar show the badge with the download glyph for the GUI and pack installer EXEs. Once the pack installer progress screen is implemented, check that it uses the approved rider illustration.
- Open the Downloader and Mod Pack desktop windows. Check that three Brahmins walk along the footer while the window is idle and during download activity. Check that the download status and progress stay readable.
- Asset sync and 45 downloader workspace tests passed locally. Interactive colour, resize, and native Windows checks remain pending.

## Windows download QA without Fallout 76

Use the extracted QA bundle and run `Start-QA.cmd`. It passes `--qa-root` to the pack-specific installer and selects the scratch `Game` and `Config` folders. The empty `Game/Fallout76.exe` is a folder-detection marker. After the preview, click **Start download**. QA installs one verified file of at most 64 MiB from the live signed pack and prefers a configured archive so you can check its INI entry. Use the ordinary launcher for a full-pack install.

## Local pack installation prototype

The fixture-directory test covers installation, updating, rollback of an interrupted file operation, undo, and preservation of a locally edited file. It passed on Linux. The prototype accepts explicit game and Documents paths. A fixture verifies a Steam library outside its default root and an Xbox/Game Pass installation on another drive. The GUI offers a folder picker and keeps both storefronts selectable when detected. Native QA should confirm Steam writes Fallout76Custom.ini and Xbox/Game Pass writes Project76Custom.ini without changing the other file. Native Windows verification remains pending. The Linux config fixture confirms an INI edit made after preview is rejected and a successful apply saves a backup.

## Remaining release work

The 0.24.0 checkpoint passed 50 workspace tests, including storefront/build-to-library selection and simulated lost-promotion recovery. The manager and Windows GUI passed compile checks. These results cover fixtures and compilation. Live retention cleanup, actual Windows executable metadata, and game loads still need native testing.

The local publisher regression simulates a successful remote promotion with a lost response and verifies that recovery retains a single publication. Native Windows running-game and disk-space checks and live Proton release operations remain unverified.

- Verify that the pack delivers all bundled xScal files and that xScal loads the expected library on each storefront. Verify optional mods preserve dependencies shared with standard mods.
- Test a running game, insufficient space on each affected volume, a player-edited config, and a pack-supplied DLL with both free and occupied destinations. Interrupt after file writes but before finalizing the record. Relaunch to verify recovery, then verify that GUI undo cleans up the correct storefront INI while preserving unrelated entries.
- Simulate Proton accepting a promotion and losing the response. Verify that retry records one publication. Test rollback, retirement, shared payload retention, the seven-day grace period, and cleanup refusal when history or manifest verification is incomplete.

## Curated pack release gate

- In the Windows installer, check a new install and an update before downloading. Confirm the review lists removals and occupied paths, blocks concurrent installs, and asks for a new review if a file or release changes. Check a cache that shares a drive with the game. Verify xScal's supplied loadorder.txt is installed byte for byte.
- Save a pack JSON in Manager and open it in Publisher. Compare the pack preview with what actually uploads. Preview again after another publisher changes the current release. Confirm a retry reuses uploads completed during the first attempt.
- Open the signed EXE build from Publisher, check its result, and open the output folder from the same window.
- In Publisher **Mod packs → Manage published releases**, verify history marks the current publication. Preview cleanup, change the eligible files or current publication from another Publisher session, and verify confirmation requires a new preview. Test rollback, retirement, and stopping retention on the disposable share.
- Build with `make windows-pack-installer-signed` using the distribution certificate and timestamp service. Check Authenticode and its timestamp on Windows, then use that same EXE for the Steam and Xbox/Game Pass install and update runs.
- Verify incremental publishing with a same-size, same-timestamp archive edit and a config-only edit in a large pack. Confirm only changed payloads and release metadata upload and the config-only Windows update downloads no BA2 files.
- Rename an archive, reorder mods, change NSFW or dependency metadata, and remove and re-add a retained payload. Confirm reuse of identical bytes. Publish the same draft twice and verify a single release. Remove an object from an otherwise unchanged release and verify repair without a duplicate release.
- Check insufficient staging space, concurrent publish and cleanup, interrupted uploads, and a timeout after successful promotion. Confirm retry reuses staged and verified bytes and recognizes the already-promoted publication number. Ensure cleanup preserves referenced payloads.
- Update a mod config with and without player edits. Confirm the unedited copy is backed up and replaced, and the edited copy is kept unless the player chooses the published copy.

- Before building the full UI, prove a writable native Steam and Xbox/Game Pass install as a standard user. Use one real-name BA2, one xScal plugin and matching address library, and an INI merge. Publish A on Linux, install with the prototype EXE, publish B, then reopen the same EXE to update on each storefront.
- Use a disposable Viewer share. Poll while promoting the signed current record after verifying the payloads. Test interrupted publication, stale and tampered records, deliberate rollback with a higher publication number, retirement, altered payloads, an unavailable share, and a minimum installer version mismatch.
- Verify Mods-list settings persist, shared bundles and both archive lists resolve correctly, changed binaries require review, private files are excluded, and publish retry reuses verified uploads.
- Test game running, concurrent installs, low disk space, unwritable folders, path escapes, occupied DLL destinations, and recovery on relaunch after an interrupted file replacement.
- Test NSFW off, partial opt-in, opt-out, and updates with new NSFW mods. Verify undo preserves later edits and shared files. Cover redirected Documents, both config choices, intervening INI edits, and config verification.
- Have one friend on each storefront install and update unaided. Confirm keyboard access and display scaling, clear redacted errors, and successful launch with expected archives and plugins.


Run these live checks during Phase 4 QA. Record the platform, CLI version, fixture paths, and results for each check. Keep the share link, fragment, password, and account details out of QA records.

## Anonymous listing and download

Use a disposable Viewer share. Upload the contents of [qa/fixtures](../qa/fixtures)
into the share root so the manifest is at the root and `test.ba2` is inside
`mods/`. The `.ba2` is a text payload for testing transfers and checksums.
Use it only in the QA share and keep it out of your game installation.

From the repository root, load the expected SHA-256 values:

```sh
MOD_SHA256=$(sha256sum qa/fixtures/mods/test.ba2 | cut -d ' ' -f 1)
MANIFEST_SHA256=$(sha256sum qa/fixtures/fallout76_mods_versions.json | cut -d ' ' -f 1)
```

Export `BRAHMIN_SHARE_URL` in your shell to the full folder link, including its
fragment. If the share has a separate custom password, set
`BRAHMIN_SHARE_PASSWORD` as an environment variable too. Keep both values out
of commits and logs. With both expected hashes set, run:

```sh
cargo run --locked -p brahmin-core --bin proton-spike -- list
cargo run --locked -p brahmin-core --bin proton-spike -- download \
  mods/test.ba2 ./verified-test.ba2 "$MOD_SHA256"
cargo run --locked -p brahmin-core --bin proton-spike -- download \
  fallout76_mods_versions.json ./verified-manifest.json "$MANIFEST_SHA256"
```

The probe writes to a temporary file beside the output and saves it only when
the streamed bytes match the supplied hash. Pick output paths that are unused.

### Publisher verification

Install [Proton Drive CLI 0.9.0](https://proton.me/download/drive/cli/index.html)
and authenticate with `proton-drive auth login`. Use a dedicated test share and
a private sibling folder. Set `SHARED_TEST_DIR` and `PRIVATE_TEST_DIR` to
their respective remote paths, and `LOCAL_TEST_FILE` to a disposable local file.
Set `TEST_FILENAME` to its basename.

```sh
proton-drive filesystem upload "$LOCAL_TEST_FILE" "$SHARED_TEST_DIR" \
  --folder-conflict-strategy merge --file-conflict-strategy replace --json
```

1. Change the local fixture and repeat the upload. Verify through the public
   probe that it serves the new hash. Use a fresh output path. Inspect version
   history and storage usage
   to confirm the quota impact. The 0.9.0 help says replace trashes the old
   item and uploads the new one. Check Trash as part of the storage check.
2. Move the fixture into the private test folder. Verify it disappears from
   the public listing.

   ```sh
   proton-drive filesystem move "$SHARED_TEST_DIR/$TEST_FILENAME" "$PRIVATE_TEST_DIR" --json
   ```

3. Move it back and verify the public probe can download it again through the
   same folder link.

   ```sh
   proton-drive filesystem move "$PRIVATE_TEST_DIR/$TEST_FILENAME" "$SHARED_TEST_DIR" --json
   ```

4. Use the disposable private folder to back up and restore a fixture catalog
   with the [publisher commands](publisher.md#back-up-and-restore-the-private-catalog).
   Compare the restored JSON with the original. Verify that a second restore to
   the same local path fails and preserves the existing file.
5. Select a dummy config and a nested app file through the publisher's **Browse files…**
   picker. Confirm the dry run lists their paths below `extra/`, publish
   them to the disposable Viewer share, then download and hash both public
   copies. Confirm the downloader manifest still lists the regular bundles.
6. Record the outcomes during Phase 4 QA.

## Recorded results

On 2026-11-30, the Linux probe listed the disposable Viewer share without
signing in. It streamed `mods/test.ba2` and
`fallout76_mods_versions.json` to disk and verified both against the local
fixture hashes.

On 2026-11-30, the Linux publisher used the authenticated Proton Drive CLI
0.9.0 to back up a dummy catalog to a disposable private folder and restore it
to a fresh local path. The parsed JSON matched the original. A second restore
to the same path was rejected and the existing file's SHA-256 stayed the same.

Authenticated replacement, storage, and move checks passed in 0.20.0 and 0.21.0 (below).

For 0.2.0, the Linux verification matched the authenticated upload folder
ID against the existing Viewer link and rejected a folder without a public
link. Live metadata rejected a shared backup destination and let the private
QA folder reach the upload step. Uploads were simulated during those checks.
Both public fixture downloads passed SHA-256 verification after the backend
changed to path-based lookup.

For 0.3.0, `make all` built the Linux admin, Linux downloader, and x64
Windows downloader. Under Wine, the Windows executable reported its version,
listed the QA Viewer catalog, and installed `qa-test` into a scratch folder.
The downloaded file matched the local fixture byte for byte. Native Windows
desktop and packaging QA remain pending.

For 0.4.0, `make all` built both Linux GUI and TUI variants and the Windows
client. A staged `make install` placed both combined Linux binaries in
`usr/local/bin/` under the staging root. The Linux TUI listed the live
Viewer catalog and downloaded a byte-identical QA fixture. The Windows
GUI-enabled build reported version 0.4.0 under Wine using its CLI.
Interactive GUI verification is pending.

For 0.6.0, all 15 workspace tests passed. Formatting and Clippy passed.
The Linux GUI and TUI release binaries were staged with `make install`,
and both Windows client variants cross-compiled. Both Linux TUIs opened
About with **V**, returned to the main screen, and quit normally. Both
Linux GUIs opened and displayed the full-width animated status bar.
Interactive GUI About navigation and native Windows UI remain to verify.

## 0.6.0 code and security review

The review covered manifest path validation, staged bundle installation,
authenticated publisher destinations, and dependency advisories. The release
rejects Windows console-device paths and strips control characters from
external values displayed in terminal status and About views.

- A local process with write access to the mods directory can change a
  destination parent between validation and final placement. The downloader
  checks for symbolic links and reparse points, and its lock coordinates
  downloader instances. It still resolves final placement by pathname.
- A local I/O failure during the final per-file commits can leave a verified
  bundle partly installed. A rerun can complete installation.
- Publishing verifies the prior manifest before replacement. Concurrent
  publishers can both pass that check before either writes the replacement,
  so the last write can omit another publisher's additions.

On 2026-12-01, a refreshed `cargo audit` flagged three transitive crypto
advisories and an unmaintained `chrono` warning. The Proton crates at 0.14.0
still require the same `pgp` 0.21 and `chrono` 0.4 series.

- `crypto-bigint` 0.5.5 uses affected timing-variable arithmetic.
  [RUSTSEC-2026-0387](https://rustsec.org/advisories/RUSTSEC-2026-0387.html)
- `curve25519-dalek` 4.1.3 is flagged for an AVX-512 arithmetic bug. RustSec
  lists building 4.1.3 with stable Rust as a workaround, and the release
  verification used stable Rust.
  [RUSTSEC-2026-0620](https://rustsec.org/advisories/RUSTSEC-2026-0620.html)
- `rsa` 0.9.10 is flagged for a timing side channel in private-key operations.
  [RUSTSEC-2023-0071](https://rustsec.org/advisories/RUSTSEC-2023-0071.html)
- `chrono` 0.4.45 is flagged as unmaintained.
  [RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543.html)

## 0.7.0 settings and error reporting

All 16 workspace tests passed, along with formatting and Clippy. All four
Linux variants were staged and both Windows client variants cross-compiled.
In both Linux TUIs, starting a load or upload without a link opened Settings
and explained how to obtain the complete Viewer link. With a disposable
catalog and a simulated Proton Drive CLI error, the publisher accepted a
pasted link and password, reached upload confirmation, and recorded the
failure with the link credentials redacted. The test used dummy data and
made no live upload. The publisher TUI also saved a bundle with a custom
name and version. Linux GUI and native Windows interaction remain to verify.

## 0.7.4 downloader status panel and build information

The Linux downloader TUI displayed a missing-link error in the lower half
of the catalog view without opening the full Error log. Both Linux TUIs
displayed the build target, profile, compiler, and Git revision in About.
All 16 workspace tests passed, as did formatting and Clippy. Linux release
variants were staged and both Windows downloader variants cross-compiled.
Interactive GUI layout and native Windows interaction remain to verify.


## Publisher Nexus Mods search

Use a scratch catalog and a known Fallout 76 mod name. With
`NEXUS_MODS_API_KEY` unset, choose **Search Nexus Mods** and check that
up to six Fallout 76 mod pages appear. Select a page, save, and reopen
the mod to confirm the URL persists. Use **Search in browser** to check
the filtered DuckDuckGo search. If testing with a personal Nexus Mods
key, keep it out of output, screenshots, and committed files.

## 0.20.0 live publishing on a disposable share

On 2026-12-01 (UTC 2026-12-02), with `proton-drive-rs` and `proton-sdk` 0.14.0,
the Linux publisher and downloader ran against a new Viewer share,
`/my-files/Brahmin_QA_Public`, with `BRAHMIN_PRIVATE_DIR` set to the unshared
`/my-files/Brahmin_QA_Private`. Two fixture mods held three random files.

1. **Backup and restore.** `backup` uploaded a fixture catalog and `restore`
   wrote a valid copy to a new path. A second restore to that path was refused.
   A backup into the shared `Fallout76_Public` folder was refused before any
   upload.
2. **First publish.** The first dry run, made minutes after the link was
   created, failed the destination check ("must be a folder with a public
   link"), although `proton-drive filesystem info` reported the link
   moments later. The retry passed. The dry run listed three uploads below
   `mods/<sha256>/`, and the publish verified them. `brahmin-client list`
   showed both mods. The three downloads matched the local files' SHA-256.
3. **Replace and unpublish.** Changing QA Alpha's archive (1.0 → 1.1) and
   unsharing QA Beta uploaded one file to a new content path. The old Alpha file
   and both Beta files were listed as staying on Drive. The downloader listed
   only Alpha 1.1, and its download matched the new file.
4. **Rollback.** `catalog-history` listed the outgoing catalog.
   `rollback` to it republished Alpha 1.0 and Beta without uploads, and the
   downloaded Beta files matched. Rolling forward to the 1.1 catalog worked
   the same way.
5. **Unreferenced cleanup.** In the TUI, Show remote (R) listed five files, and
   Trash unreferenced (T, Y) moved the three files no catalog used to Trash.
   The manifest and Alpha 1.1 remained, and Alpha 1.1 still downloaded intact.
6. **Rollback after cleanup.** A rollback to the first catalog was refused
   and named the three trashed files.

No share token or fragment appeared in any command output.

## 0.21.0 storage, moves, install tracking, and apps

On 2026-12-01 (UTC 2026-12-02), with Proton Drive CLI 0.9.0 and the same
disposable folders:

1. **Storage after a replace upload.** A 1 MiB file uploaded to a test folder
   reported 1,048,723 bytes. Uploading a different 1 MiB file with the same
   name and `-f replace` left one visible file but reported 2,097,446 bytes
   and two descendants: the old copy moved to Trash and still counts until
   Trash is emptied. The publisher avoids replace uploads by writing changed
   files to new `<sha256>` paths; files moved to Trash by **Show remote**
   count the same way until Trash is emptied.
2. **Moves.** Moving the file to the private folder removed it from the public
   listing. Moving it back made it listed again, and the public probe's
   download matched its SHA-256.
3. **Install tracking.** QA Alpha 1.1 installed into a fresh folder and
   `list --mods-dir` marked it installed. After QA Alpha 1.2 renamed its
   archive, `list` showed **update available**. The update installed the new
   archive, matched its SHA-256, and removed the old one. QA Beta then installed and showed as installed.
4. **Unpublished mods.** After its config was edited locally, QA Beta was
   unshared and published. The downloader TUI listed it as no longer
   published; **X** and **Y** removed its archive, kept the edited config
   ("kept 1 you changed"), and dropped it from `installed_mods.json`.
5. **Apps.** `app-set` added an app with Linux and Windows builds. The preview
   listed **New app** and two uploads under `apps/<sha256>/`, and both builds
   downloaded intact through the public link. After `app-unshare` and a
   publish, the preview listed **Remove app**. **Show remote** then moved five
   unreferenced mod and app files to Trash and reported "5 files moved".

The publisher's new retry of the public-link check (3 and 10 seconds) was
not run live, because replacing the QA folder's link was not permitted in
this session, and it has no automated test. To check it, create a new
Viewer link and publish a dry run immediately.
