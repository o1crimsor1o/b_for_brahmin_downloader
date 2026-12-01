use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::{self, File},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    catalog::{AdminCatalog, ExtraFile},
    integrity::{hash_reader, is_sha256},
    manifest::{is_relative_path, validate_destinations},
};

use crate::store;

pub fn root(mods_root: &Path) -> PathBuf {
    env::var_os("EXTRACONF_DIR")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| mods_root.join("Data"))
}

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

pub fn save_selection(catalog_path: &Path, root: &Path, selected: &BTreeSet<String>) -> Result<()> {
    let _lock = store::lock_catalog(catalog_path)?;
    let mut catalog = store::load_or_create_catalog(catalog_path)?;
    validate_destinations(selected.iter().map(|name| ("extra files", name.as_str())))?;
    let mut files = BTreeMap::new();
    if !selected.is_empty() {
        let root = root.canonicalize().context("opening EXTRACONF_DIR")?;
        for name in selected {
            let (_, file) = scan(&root, name)?;
            files.insert(name.clone(), file);
        }
    }
    catalog.extra_files = files;
    store::save_catalog(catalog_path, &catalog)
}

pub fn validate_entries(catalog: &AdminCatalog) -> Result<()> {
    validate_destinations(
        catalog
            .extra_files
            .keys()
            .map(|name| ("extra files", name.as_str())),
    )?;
    for (name, file) in &catalog.extra_files {
        ensure!(
            is_sha256(&file.sha256),
            "invalid SHA-256 for extra file {name:?}"
        );
    }
    Ok(())
}

pub struct Upload {
    pub source: PathBuf,
    pub remote_path: String,
    pub sha256: String,
    pub size_bytes: u64,
}

pub fn prepare(catalog: &AdminCatalog, mods_root: &Path) -> Result<Vec<Upload>> {
    validate_entries(catalog)?;
    if catalog.extra_files.is_empty() {
        return Ok(Vec::new());
    }
    let root = root(mods_root)
        .canonicalize()
        .context("opening EXTRACONF_DIR")?;
    catalog
        .extra_files
        .iter()
        .map(|(name, expected)| {
            let (source, actual) = scan(&root, name)?;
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
        .collect()
}

fn scan(root: &Path, name: &str) -> Result<(PathBuf, ExtraFile)> {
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
    Ok((resolved, ExtraFile { sha256, size_bytes }))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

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
