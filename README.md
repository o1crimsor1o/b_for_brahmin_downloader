# B-for-Brahmin Downloader

A planned Fallout 76 mod and app distribution system backed by Proton Drive.
The repository currently contains the Phase 0 Rust workspace and a CLI for
verifying account-free access to a public folder. See [plan.md](plan.md) for
the architecture and later milestones.

## Local development

Install Rust 1.96 or newer with Cargo, rustfmt, and Clippy. From the repository root:

```sh
cargo build --workspace --locked
cargo test --workspace --locked
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo run --locked -p brahmin-core --bin proton-spike -- --help
```

## Live Drive verification during QA

Use a disposable Viewer share. Put a test `.ba2` under `mods/` and
`fallout76_mods_versions.json` at the root. Record the SHA-256 of each local
fixture before uploading it (for example, with `sha256sum` on Linux).

Export `BRAHMIN_SHARE_URL` in your shell to the full folder link, including its
fragment. If the share has a separate custom password, set
`BRAHMIN_SHARE_PASSWORD` as an environment variable too. Keep both values out
of commits and logs. Set `MOD_SHA256` and `MANIFEST_SHA256` to the recorded
hashes before running:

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

4. Record the outcomes during Phase 4 QA.
