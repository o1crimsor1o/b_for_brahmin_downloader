//! Private catalog storage, locking, and staging folders.
//!
//! Writes go to a temporary file beside the target and are renamed into place, so a crash leaves
//! the old or the new catalog and never a partial one.

use std::{
    fs::{File, OpenOptions},
    io::{BufReader, BufWriter, ErrorKind, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use brahmin_core::catalog::AdminCatalog;
use serde::de::DeserializeOwned;
use tempfile::NamedTempFile;

/// Creates an owner-only temporary folder in the system temporary directory. Use [`upload_staging`]
/// for large files.
///
/// # Errors
///
/// Fails when the folder cannot be created.
pub fn private_staging() -> Result<tempfile::TempDir> {
    private_staging_in(&std::env::temp_dir())
}

/// Creates an owner-only temporary folder in the user's cache directory.
///
/// Upload copies can be several gigabytes, and `/tmp` is often RAM-backed.
///
/// # Errors
///
/// Fails when the cache directory is unknown or the folder cannot be created.
pub fn upload_staging() -> Result<tempfile::TempDir> {
    let dirs = directories::ProjectDirs::from("org", "B-for-Brahmin", "brahmin-admin")
        .context("locating the user cache directory for upload staging")?;
    let cache = dirs.cache_dir();
    std::fs::create_dir_all(cache).with_context(|| format!("creating {cache:?}"))?;
    private_staging_in(cache)
}

/// Creates an owner-only temporary folder in `directory`. It is deleted when dropped.
///
/// # Errors
///
/// Fails when the folder cannot be created.
pub(crate) fn private_staging_in(directory: &Path) -> Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("brahmin-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    builder
        .tempdir_in(directory)
        .with_context(|| format!("creating private staging directory in {directory:?}"))
}

/// Reads a JSON file.
///
/// # Errors
///
/// Fails when the file cannot be opened or does not match `T`. A missing file keeps its
/// [`std::io::Error`] as the source.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let file = File::open(path).with_context(|| format!("opening {path:?}"))?;
    serde_json::from_reader(BufReader::new(file)).with_context(|| format!("reading {path:?}"))
}

/// Reads the private catalog, or returns an empty one when the file does not exist.
///
/// # Errors
///
/// Fails when the file exists but cannot be read, or its mod lists are invalid.
pub fn load_or_create_catalog(path: &Path) -> Result<AdminCatalog> {
    match read_json::<AdminCatalog>(path) {
        Ok(catalog) => {
            catalog.validate_mod_lists()?;
            Ok(catalog)
        }
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == ErrorKind::NotFound) =>
        {
            Ok(AdminCatalog {
                schema_version: 1,
                mods: Default::default(),
                extra_files: Default::default(),
                mod_lists: Default::default(),
                apps: Default::default(),
            })
        }
        Err(error) => Err(error),
    }
}

/// Returns the lock file beside a catalog.
pub fn catalog_lock_path(path: &Path) -> PathBuf {
    let mut lock_path = path.as_os_str().to_os_string();
    lock_path.push(".lock");
    lock_path.into()
}

/// Waits for the exclusive lock on a catalog. The lock is held until the returned file is dropped.
///
/// Hold it across the whole read, change, and save, or another publisher's changes can be lost.
///
/// # Errors
///
/// Fails when the lock file cannot be opened or locked.
pub fn lock_catalog(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(catalog_lock_path(path))
        .context("opening catalog lock")?;
    file.lock().context("locking catalog")?;
    Ok(file)
}

/// Saves the catalog, replacing any existing file.
///
/// # Errors
///
/// Fails when the catalog is invalid or cannot be written.
pub fn save_catalog(path: &Path, catalog: &AdminCatalog) -> Result<()> {
    write_catalog(path, catalog, true)
}

/// Saves the catalog only if `path` does not exist.
///
/// # Errors
///
/// Fails when the catalog is invalid, the file exists, or it cannot be written.
pub fn save_new_catalog(path: &Path, catalog: &AdminCatalog) -> Result<()> {
    write_catalog(path, catalog, false)
}

/// Checks and writes a catalog.
///
/// # Errors
///
/// Fails when the schema is unsupported, a mod list is invalid, or the file cannot be written.
fn write_catalog(path: &Path, catalog: &AdminCatalog, replace: bool) -> Result<()> {
    ensure!(
        catalog.schema_version == 1,
        "unsupported catalog schema version"
    );
    catalog.validate_mod_lists()?;
    write_json(path, catalog, replace)
}

/// Writes formatted JSON durably. With `replace` false, an existing file is kept and reported as an
/// error.
///
/// # Errors
///
/// Fails when the data cannot be serialized or the file cannot be written.
pub fn write_json(path: &Path, data: &impl serde::Serialize, replace: bool) -> Result<()> {
    let directory = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = NamedTempFile::new_in(directory).context("creating temporary catalog")?;
    {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        serde_json::to_writer_pretty(&mut writer, data)?;
        writer.write_all(b"\n")?;
        writer.flush()?;
    }
    temporary.as_file().sync_all()?;
    if replace {
        temporary.persist(path).context("saving catalog")?;
    } else {
        temporary
            .persist_noclobber(path)
            .context("saving restored catalog")?;
    }
    // Sync the folder too, or the rename itself can be lost in a power failure.
    File::open(directory)?.sync_all()?;
    Ok(())
}
