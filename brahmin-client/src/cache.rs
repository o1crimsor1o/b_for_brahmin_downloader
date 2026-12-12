//! The last catalog loaded from each Viewer link, so the downloader can show it while it checks for updates, or
//! when the share can't be reached. Files are named by the link's SHA-256, so the link itself is never stored.

use std::{
    fs::{self, File},
    io::{BufReader, ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    detection::downloader_cache_directory, integrity::hash_reader, manifest::Manifest,
};
use tempfile::NamedTempFile;

/// Largest saved catalog that is read, in bytes. Matches the download limit.
const CACHE_BYTES: u64 = 16 * 1024 * 1024;

/// The saved catalog for `link`, or `None` when there isn't a readable one.
///
/// # Errors
///
/// Fails when the file cannot be read, is too large, or is not a valid catalog. A missing file is
/// not an error.
pub fn load(link: &str) -> Result<Option<Manifest>> {
    match downloader_cache_directory() {
        Some(directory) => load_in(&directory, link),
        None => Ok(None),
    }
}

/// Saves `catalog` as the last one loaded from `link`.
///
/// # Errors
///
/// Fails when there is no cache folder or the file cannot be written.
pub fn save(link: &str, catalog: &Manifest) -> Result<()> {
    let directory =
        downloader_cache_directory().context("the cache folder could not be determined")?;
    save_in(&directory, link, catalog)
}

/// Returns the cache file for a link.
///
/// # Errors
///
/// Fails when hashing fails.
fn path(directory: &Path, link: &str) -> Result<PathBuf> {
    let (sha256, _) = hash_reader(link.as_bytes())?;
    Ok(directory.join(format!("catalog-{}.json", &sha256[..32])))
}

/// Loads a link's catalog from a given folder.
///
/// # Errors
///
/// Fails for the same reasons as [`load`].
fn load_in(directory: &Path, link: &str) -> Result<Option<Manifest>> {
    let path = path(directory, link)?;
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("opening {path:?}")),
    };
    let mut bytes = Vec::new();
    BufReader::new(file)
        .take(CACHE_BYTES + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("reading {path:?}"))?;
    ensure!(
        bytes.len() as u64 <= CACHE_BYTES,
        "the saved catalog {path:?} is too large"
    );
    let catalog: Manifest = serde_json::from_slice(&bytes)
        .with_context(|| format!("reading the saved catalog {path:?}"))?;
    catalog.validate()?;
    Ok(Some(catalog))
}

/// Saves a link's catalog in a given folder, creating the folder if needed.
///
/// # Errors
///
/// Fails when the folder or file cannot be written.
fn save_in(directory: &Path, link: &str, catalog: &Manifest) -> Result<()> {
    fs::create_dir_all(directory).with_context(|| format!("creating {directory:?}"))?;
    let path = path(directory, link)?;
    let mut temporary = NamedTempFile::new_in(directory).context("saving the catalog")?;
    temporary.write_all(&serde_json::to_vec(catalog)?)?;
    temporary.as_file().sync_all()?;
    temporary
        .persist(&path)
        .with_context(|| format!("saving the catalog to {path:?}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each link has its own file, and no file name reveals the link.
    #[test]
    fn keeps_one_catalog_per_link_without_storing_the_link() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let link = "https://drive.proton.me/urls/EXAMPLE#secret-key";
        let catalog: Manifest = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "last_updated": "2026-12-01T00:00:00Z",
            "apps": [],
            "presets": [],
            "mods": []
        }))?;
        assert_eq!(load_in(folder.path(), link)?, None);
        save_in(folder.path(), link, &catalog)?;
        assert_eq!(load_in(folder.path(), link)?, Some(catalog));
        assert_eq!(
            load_in(folder.path(), "https://drive.proton.me/urls/OTHER#key")?,
            None
        );
        for entry in fs::read_dir(folder.path())? {
            let name = entry?.file_name().into_string().unwrap_or_default();
            assert!(
                !name.contains("EXAMPLE") && !name.contains("secret"),
                "{name}"
            );
        }
        Ok(())
    }
}
