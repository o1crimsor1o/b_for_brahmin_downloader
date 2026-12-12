//! Private catalog backup and restore on Proton Drive.
//!
//! The catalog names unshared mods and holds maintainer notes, so every path here is checked to be
//! outside the public share. Uploads also check that no folder above the backup is shared.

use std::path::Path;

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    backend::{ConflictStrategy, ProtonBackend},
    catalog::AdminCatalog,
    integrity::is_sha256,
    manifest::is_relative_path,
};

use crate::{drive::CliBackend, drive_path, store};

/// Private archive folder used unless `BRAHMIN_PRIVATE_DIR` is set.
pub const DEFAULT_PRIVATE_DIR: &str = "/my-files/Fallout76_Private_Archive";
/// Name of the backup file in the private archive.
const CATALOG_FILENAME: &str = "admin_catalog.json";

/// Uploads the private catalog to the private archive and returns its Drive path.
///
/// # Errors
///
/// Fails when the catalog is invalid, the archive is inside the public share or has shared access,
/// or the upload fails.
pub async fn upload(catalog: &Path, shared: &str, private: &str) -> Result<String> {
    let remote = private_catalog_path(shared, private)?;
    let catalog: AdminCatalog = store::read_json(catalog)?;
    validate_catalog(&catalog)?;
    let staging = store::private_staging()?;
    let staged_catalog = staging.path().join(CATALOG_FILENAME);
    store::save_catalog(&staged_catalog, &catalog)?;
    let verified = CliBackend::verify_private_backup_directory(private, CATALOG_FILENAME).await?;
    CliBackend::new(None)
        .upload_file(&staged_catalog, &verified, ConflictStrategy::Replace)
        .await?;
    Ok(remote)
}

/// Downloads the catalog backup to a new local file.
///
/// # Errors
///
/// Fails when `destination` exists, the archive path is inside the public share, or the backup
/// cannot be downloaded or is invalid.
pub async fn restore(destination: &Path, shared: &str, private: &str) -> Result<()> {
    let remote = private_catalog_path(shared, private)?;
    match destination.symlink_metadata() {
        Ok(_) => anyhow::bail!("restore destination already exists: {destination:?}"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("checking restore destination"),
    }
    let staging = store::private_staging()?;
    CliBackend::download_private_file(&remote, staging.path()).await?;
    let staged_catalog = staging.path().join(CATALOG_FILENAME);
    ensure!(
        staged_catalog.symlink_metadata()?.is_file(),
        "backup must download as a regular catalog file"
    );
    let catalog: AdminCatalog = store::read_json(&staged_catalog)?;
    validate_catalog(&catalog)?;
    store::save_new_catalog(destination, &catalog)?;
    Ok(())
}

/// Returns the backup's Drive path.
///
/// # Errors
///
/// Fails when it would be inside the public share.
fn private_catalog_path(shared: &str, private: &str) -> Result<String> {
    ensure_outside_share(shared, private, CATALOG_FILENAME)?;
    Ok(format!("{private}/{CATALOG_FILENAME}"))
}

/// Checks by path that a private file would not land in the public share. Letter case is ignored.
///
/// # Errors
///
/// Fails when a path is invalid or the file would be at or below `shared`.
pub fn ensure_outside_share(shared: &str, private: &str, filename: &str) -> Result<()> {
    let shared_key = drive_path(shared)?;
    let private_key = drive_path(private)?;
    let destination = format!("{private_key}/{}", filename.to_lowercase());
    ensure!(
        destination != shared_key
            && !destination
                .strip_prefix(&shared_key)
                .is_some_and(|suffix| suffix.starts_with('/')),
        "private archive files must be outside the public share"
    );
    Ok(())
}

/// Checks a catalog before it is backed up or restored.
///
/// # Errors
///
/// Fails when the schema is unsupported, a mod lacks an ID or name, or a file has an unsafe path or
/// malformed hash.
fn validate_catalog(catalog: &AdminCatalog) -> Result<()> {
    ensure!(
        catalog.schema_version == 1,
        "unsupported catalog schema version"
    );
    for (id, entry) in &catalog.mods {
        ensure!(!id.trim().is_empty(), "empty mod ID");
        ensure!(!entry.name.trim().is_empty(), "empty name for mod {id:?}");
        for (filename, file) in &entry.files {
            ensure!(
                is_relative_path(filename),
                "invalid catalog filename {filename:?} in mod {id:?}"
            );
            ensure!(
                is_sha256(&file.sha256),
                "invalid SHA-256 for {filename:?} in mod {id:?}"
            );
        }
    }
    crate::extra::validate_entries(catalog)?;
    Ok(())
}
