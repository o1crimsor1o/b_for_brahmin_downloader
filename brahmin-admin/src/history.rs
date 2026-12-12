//! Saved copies of earlier public catalogs.
//!
//! Each publish first saves the outgoing public catalog to the private archive. A rollback
//! republishes one of these copies.

use std::{fs, io::Read};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    backend::{ConflictStrategy, ProtonBackend},
    manifest::{Manifest, is_relative_path},
};

use crate::{backup, drive::CliBackend, plan, store};

/// Start of every saved catalog's file name.
const PREFIX: &str = "fallout76_mods_versions-";
/// End of every saved catalog's file name.
const SUFFIX: &str = ".json";
/// Largest saved catalog that is read, in bytes.
const MANIFEST_LIMIT: u64 = 16 * 1024 * 1024;

/// The private archive folder that holds catalog backups and saved public catalogs.
///
/// Reads `BRAHMIN_PRIVATE_DIR` and falls back to [`backup::DEFAULT_PRIVATE_DIR`].
pub fn private_dir() -> String {
    std::env::var("BRAHMIN_PRIVATE_DIR")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| backup::DEFAULT_PRIVATE_DIR.to_owned())
}

/// Names a saved catalog after its `last_updated` stamp so names sort by age.
///
/// # Errors
///
/// Fails when the timestamp is blank or longer than 64 characters.
pub fn file_name(last_updated: &str) -> Result<String> {
    let stamp: String = last_updated
        .trim()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect();
    ensure!(
        !stamp.is_empty() && stamp.len() <= 64,
        "cannot name a saved catalog for timestamp {last_updated:?}"
    );
    Ok(format!("{PREFIX}{stamp}{SUFFIX}"))
}

/// Returns whether a file name is one that [`file_name`] could have made.
pub fn is_saved_catalog(name: &str) -> bool {
    name.len() > PREFIX.len() + SUFFIX.len()
        && name.starts_with(PREFIX)
        && name.ends_with(SUFFIX)
        && !name.contains('/')
        && is_relative_path(name)
}

/// Saves the outgoing public catalog privately so it can be restored later.
///
/// Returns the saved file's name.
///
/// # Errors
///
/// Fails when the archive is inside the public share or has shared access, or the upload fails.
pub async fn save(private: &str, shared: &str, last_updated: &str, bytes: &[u8]) -> Result<String> {
    let name = file_name(last_updated)?;
    backup::ensure_outside_share(shared, private, &name)?;
    let staging = store::private_staging()?;
    let staged = staging.path().join(&name);
    fs::write(&staged, bytes).context("staging the saved public catalog")?;
    let verified = CliBackend::verify_private_backup_directory(private, &name).await?;
    CliBackend::new(None)
        .upload_file(&staged, &verified, ConflictStrategy::Replace)
        .await
        .context("saving the public catalog to the private archive")?;
    Ok(name)
}

/// Lists saved catalogs, newest first.
///
/// # Errors
///
/// Fails when the archive cannot be listed.
pub async fn list(private: &str) -> Result<Vec<String>> {
    let mut names: Vec<_> = CliBackend::list_private_files(private)
        .await
        .with_context(|| format!("listing saved catalogs in {private}"))?
        .into_iter()
        .filter(|name| is_saved_catalog(name))
        .collect();
    names.sort_unstable_by(|left, right| right.cmp(left));
    Ok(names)
}

/// Downloads and checks a saved catalog.
///
/// # Errors
///
/// Fails when the name is not a saved catalog, the download fails, or the catalog is too large or
/// invalid.
pub async fn load(private: &str, name: &str) -> Result<Manifest> {
    ensure!(
        is_saved_catalog(name),
        "invalid saved catalog name {name:?}"
    );
    let staging = store::private_staging()?;
    CliBackend::download_private_file(&format!("{private}/{name}"), staging.path())
        .await
        .with_context(|| format!("downloading saved catalog {name:?}"))?;
    let staged = staging.path().join(name);
    ensure!(
        staged.symlink_metadata()?.is_file(),
        "saved catalog must download as a regular file"
    );
    let mut bytes = Vec::new();
    fs::File::open(&staged)?
        .take(MANIFEST_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MANIFEST_LIMIT,
        "saved catalog exceeds 16 MiB"
    );
    let manifest: Manifest = serde_json::from_slice(&bytes)
        .with_context(|| format!("reading saved catalog {name:?}"))?;
    manifest.validate()?;
    plan::validate_remote_paths(&manifest)?;
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Names sort by age and can be told apart from other files in the archive.
    #[test]
    fn names_saved_catalogs_by_timestamp() -> Result<()> {
        let name = file_name("2026-12-01T19:52:00Z")?;
        assert_eq!(name, "fallout76_mods_versions-2026-12-01T19-52-00Z.json");
        assert!(is_saved_catalog(&name));
        assert!(file_name("2026-12-02T00:00:00Z")? > name);
        assert!(!is_saved_catalog("fallout76_mods_versions.json"));
        assert!(!is_saved_catalog("admin_catalog.json"));
        assert!(!is_saved_catalog("fallout76_mods_versions-../x.json"));
        assert!(file_name("  ").is_err());
        Ok(())
    }
}
