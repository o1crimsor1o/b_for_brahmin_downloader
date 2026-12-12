//! Standalone files published under `extra/`.
//!
//! These files belong to no mod and are not in the public manifest. Entries saved by older versions
//! have no `source` and are relative to `Data`. They keep their original public path when they are
//! selected again.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    path::{Path, PathBuf},
};

#[cfg(any(feature = "gui", all(test, unix)))]
use std::fs;

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    catalog::{AdminCatalog, ExtraFile},
    integrity::{hash_reader, is_sha256},
    manifest::{is_relative_path, validate_destinations},
    parallel,
};

use crate::store;

/// Returns an entry's path relative to the mods folder.
fn source_name(remote_name: &str, file: &ExtraFile) -> String {
    file.source
        .clone()
        .unwrap_or_else(|| format!("Data/{remote_name}"))
}

/// Returns every selected file, relative to the mods folder.
pub fn selected_sources(catalog: &AdminCatalog) -> BTreeSet<String> {
    catalog
        .extra_files
        .iter()
        .map(|(name, file)| source_name(name, file))
        .collect()
}

/// Lists every publishable file below a folder, sorted. Symbolic links and names unsafe on Windows
/// are left out.
///
/// # Errors
///
/// Fails when a folder cannot be read.
#[cfg(any(feature = "gui", all(test, unix)))]
pub fn browse(root: &Path) -> Result<Vec<String>> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).with_context(|| format!("reading {directory:?}"))? {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file()
                && let Some(relative) = path.strip_prefix(root)?.to_str()
                && is_relative_path(relative)
            {
                files.push(relative.to_owned());
            }
        }
    }
    files.sort();
    Ok(files)
}

/// Replaces the saved selection. `selected` is relative to `root`.
///
/// # Errors
///
/// Fails for the same reasons as [`apply_selection`], or when the catalog cannot be read or saved.
pub fn save_selection(catalog_path: &Path, root: &Path, selected: &BTreeSet<String>) -> Result<()> {
    let _lock = store::lock_catalog(catalog_path)?;
    let mut catalog = store::load_or_create_catalog(catalog_path)?;
    apply_selection(&mut catalog, catalog_path, root, selected)?;
    store::save_catalog(catalog_path, &catalog)
}

/// Replaces the selection in a catalog and hashes every file.
///
/// # Errors
///
/// Fails when a path is unsafe, unreadable, or a symbolic link, the private catalog is selected, or
/// two files would share a public path.
pub fn apply_selection(
    catalog: &mut AdminCatalog,
    catalog_path: &Path,
    root: &Path,
    selected: &BTreeSet<String>,
) -> Result<()> {
    validate_destinations(selected.iter().map(|name| ("extra files", name.as_str())))?;
    let previous_paths: BTreeMap<_, _> = catalog
        .extra_files
        .iter()
        .map(|(name, file)| (source_name(name, file), name.as_str()))
        .collect();
    let mut files = BTreeMap::new();
    if !selected.is_empty() {
        let root = root.canonicalize().context("opening the mods directory")?;
        let private_catalog = catalog_path.canonicalize().ok();
        let names: Vec<_> = selected.iter().collect();
        let scans = parallel::try_map(&names, |name| scan(&root, name))?;
        for (name, (source, mut file)) in names.into_iter().zip(scans) {
            ensure!(
                private_catalog.as_ref() != Some(&source),
                "the private admin catalog cannot be shared"
            );
            file.source = Some(name.clone());
            let remote_name = previous_paths.get(name).copied().unwrap_or(name);
            ensure!(
                files.insert(remote_name.to_owned(), file).is_none(),
                "selected files would share the same public path {remote_name:?}"
            );
        }
    }
    validate_destinations(files.keys().map(|name| ("extra files", name.as_str())))?;
    catalog.extra_files = files;
    Ok(())
}

/// Checks the catalog's standalone entries.
///
/// # Errors
///
/// Fails when a path is unsafe or repeated, a source has a different file name than its public
/// path, or a hash is malformed.
pub fn validate_entries(catalog: &AdminCatalog) -> Result<()> {
    validate_destinations(
        catalog
            .extra_files
            .keys()
            .map(|name| ("extra files", name.as_str())),
    )?;
    let sources = selected_sources(catalog);
    ensure!(
        sources.len() == catalog.extra_files.len(),
        "duplicate local extra files"
    );
    validate_destinations(sources.iter().map(|name| ("extra files", name.as_str())))?;
    for (name, file) in &catalog.extra_files {
        if let Some(source) = &file.source {
            ensure!(
                name.rsplit('/').next() == source.rsplit('/').next(),
                "extra file {name:?} must keep its source filename"
            );
        }
        ensure!(
            is_sha256(&file.sha256),
            "invalid SHA-256 for extra file {name:?}"
        );
    }
    Ok(())
}

/// A standalone file that is ready to publish.
pub struct Upload {
    /// Canonical local path.
    pub source: PathBuf,
    /// Path in the share, below `extra/`.
    pub remote_path: String,
    /// SHA-256 of the contents.
    pub sha256: String,
    /// Size in bytes.
    pub size_bytes: u64,
}

/// Hashes the selected files again and returns them for upload.
///
/// # Errors
///
/// Fails when an entry is invalid or a file changed since it was selected.
pub fn prepare(catalog: &AdminCatalog, mods_root: &Path) -> Result<Vec<Upload>> {
    validate_entries(catalog)?;
    if catalog.extra_files.is_empty() {
        return Ok(Vec::new());
    }
    let root = mods_root
        .canonicalize()
        .context("opening the mods directory")?;
    let entries: Vec<_> = catalog.extra_files.iter().collect();
    parallel::try_map(&entries, |(name, expected)| {
        let (source, actual) = scan(&root, &source_name(name, expected))?;
        ensure!(
            actual.sha256.eq_ignore_ascii_case(&expected.sha256)
                && actual.size_bytes == expected.size_bytes,
            "extra file {name:?} changed since selection; review and save it again"
        );
        Ok(Upload {
            source,
            remote_path: format!("extra/{name}"),
            sha256: actual.sha256,
            size_bytes: actual.size_bytes,
        })
    })
}

/// Hashes one file. `root` must be canonical. Returns its canonical path and an entry without a
/// source.
///
/// # Errors
///
/// Fails when the path is unsafe, passes through a symbolic link, or is not a readable regular
/// file.
pub fn scan(root: &Path, name: &str) -> Result<(PathBuf, ExtraFile)> {
    ensure!(is_relative_path(name), "invalid extra file path {name:?}");
    let path = root.join(name);
    let resolved = path
        .canonicalize()
        .with_context(|| format!("resolving {path:?}"))?;
    ensure!(
        resolved == path,
        "extra file {name:?} traverses a symbolic link"
    );
    ensure!(
        resolved.metadata()?.is_file(),
        "extra file {name:?} must be a regular file"
    );
    let (sha256, size_bytes) = hash_reader(File::open(&resolved)?)?;
    Ok((
        resolved,
        ExtraFile {
            source: None,
            sha256,
            size_bytes,
        },
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// An old `Data`-relative entry keeps its public path when the selection is saved again.
    #[test]
    fn keeps_legacy_public_paths_when_saving_mods_relative_selections() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mods = root.path().join("mods");
        let catalog_path = root.path().join("catalog.json");
        fs::create_dir_all(mods.join("Data"))?;
        fs::write(mods.join("Data/settings.ini"), b"[settings]")?;
        fs::write(mods.join("tool"), b"tool")?;
        let (sha256, size_bytes) = hash_reader(&b"[settings]"[..])?;
        fs::write(
            &catalog_path,
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 1, "mods": {}, "extra_files": {
                    "settings.ini": {"sha256": sha256, "size_bytes": size_bytes}
                }
            }))?,
        )?;
        let catalog = store::load_or_create_catalog(&catalog_path)?;
        assert_eq!(
            selected_sources(&catalog),
            BTreeSet::from(["Data/settings.ini".to_owned()])
        );
        assert_eq!(
            prepare(&catalog, &mods)?[0].remote_path,
            "extra/settings.ini"
        );

        let selected = BTreeSet::from(["Data/settings.ini".to_owned(), "tool".to_owned()]);
        save_selection(&catalog_path, &mods, &selected)?;
        let catalog = store::load_or_create_catalog(&catalog_path)?;
        assert_eq!(selected_sources(&catalog), selected);
        let paths: Vec<_> = prepare(&catalog, &mods)?
            .into_iter()
            .map(|file| file.remote_path)
            .collect();
        assert_eq!(paths, ["extra/settings.ini", "extra/tool"]);
        Ok(())
    }

    /// Nested files can be selected, symbolic links cannot, and a changed file gets a new hash.
    #[test]
    fn saves_nested_extra_files_and_excludes_symbolic_links() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("Data");
        let catalog_path = directory.path().join("catalog.json");
        fs::create_dir_all(root.join("Configs"))?;
        let name = "Configs/Sample.ini";
        fs::write(root.join(name), b"[sample]")?;
        std::os::unix::fs::symlink(root.join(name), root.join("link.ini"))?;
        assert_eq!(browse(&root)?, [name]);
        save_selection(&catalog_path, &root, &BTreeSet::from([name.to_owned()]))?;
        let catalog = store::load_or_create_catalog(&catalog_path)?;
        assert_eq!(catalog.extra_files[name].size_bytes, 8);
        assert!(
            save_selection(
                &catalog_path,
                &root,
                &BTreeSet::from(["link.ini".to_owned()])
            )
            .is_err()
        );
        fs::write(root.join(name), b"[changed]")?;
        assert_ne!(
            scan(&root, name)?.1.sha256,
            catalog.extra_files[name].sha256
        );
        Ok(())
    }
}
