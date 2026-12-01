# Proton Drive QA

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

Authenticated replacement, quota, and move checks are pending.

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
