use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use brahmin_core::manifest::MANIFEST_FILENAME;

use crate::{plan, store};

#[cfg(any(feature = "tui", feature = "gui", test))]
use {
    crate::extra,
    brahmin_core::{
        catalog::{AdminCatalog, CatalogFile, CatalogMod},
        manifest::{UpdatePolicy, validate_destinations},
    },
    std::collections::{BTreeMap, BTreeSet},
};

#[cfg(any(feature = "tui", feature = "gui", test))]
pub fn validation(catalog: &AdminCatalog) -> Result<()> {
    validate_destinations(
        catalog
            .mods
            .iter()
            .filter(|(_, entry)| entry.shared)
            .flat_map(|(id, entry)| {
                entry
                    .files
                    .iter()
                    .filter(|(_, file)| file.upload)
                    .map(move |(name, _)| (id.as_str(), name.as_str()))
            }),
    )
}

#[cfg(any(feature = "tui", feature = "gui", test))]
pub fn save(
    catalog_path: &Path,
    root: &Path,
    mods: &BTreeMap<String, bool>,
    extras: &BTreeSet<String>,
) -> Result<AdminCatalog> {
    let _lock = store::lock_catalog(catalog_path)?;
    let mut catalog = store::load_or_create_catalog(catalog_path)?;
    for (id, selected) in mods {
        let entry = catalog
            .mods
            .get_mut(id)
            .with_context(|| format!("mod {id:?} was removed; reopen the picker"))?;
        entry.shared = *selected;
    }
    extra::apply_selection(&mut catalog, catalog_path, root, extras)?;
    validation(&catalog)?;
    store::save_catalog(catalog_path, &catalog)?;
    Ok(catalog)
}

#[cfg(any(feature = "tui", feature = "gui", test))]
pub fn add_bundle(
    catalog_path: &Path,
    root: &Path,
    paths: &BTreeSet<String>,
    name: &str,
    version: &str,
) -> Result<AdminCatalog> {
    ensure!(!paths.is_empty(), "select at least one local file");
    ensure!(
        !name.trim().is_empty() && !version.trim().is_empty(),
        "enter a bundle name and version"
    );
    let id = name
        .trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-");
    let _lock = store::lock_catalog(catalog_path)?;
    let mut catalog = store::load_or_create_catalog(catalog_path)?;
    ensure!(
        !catalog.mods.keys().any(|key| key.eq_ignore_ascii_case(&id)),
        "a mod with ID {id:?} already exists"
    );
    let root = root.canonicalize().context("opening the mods directory")?;
    let private_catalog = catalog_path.canonicalize().ok();
    let mut files = BTreeMap::new();
    for path in paths {
        let (source, file) = extra::scan(&root, path)?;
        ensure!(
            private_catalog.as_ref() != Some(&source),
            "the private admin catalog cannot be shared"
        );
        let is_config = Path::new(path)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ini") || ext.eq_ignore_ascii_case("json"));
        files.insert(
            path.clone(),
            CatalogFile {
                sha256: file.sha256,
                size_bytes: file.size_bytes,
                upload: true,
                update_policy: if is_config {
                    UpdatePolicy::InstallIfMissing
                } else {
                    UpdatePolicy::Overwrite
                },
            },
        );
    }
    catalog.mods.insert(
        id,
        CatalogMod {
            name: name.trim().to_owned(),
            version: Some(version.trim().to_owned()),
            nexus_url: None,
            author: None,
            notes: None,
            shared: true,
            nsfw: None,
            presets: Vec::new(),
            tags: Vec::new(),
            requires: Vec::new(),
            load_order: None,
            ini_list: None,
            files,
        },
    );
    validation(&catalog)?;
    store::save_catalog(catalog_path, &catalog)?;
    Ok(catalog)
}

pub fn timestamp() -> Result<String> {
    Ok(time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339)?)
}

pub fn export_manifest(catalog_path: &Path, root: &Path) -> Result<PathBuf> {
    let catalog = store::load_or_create_catalog(catalog_path)?;
    export_catalog_manifest(&catalog, catalog_path, root)
}

pub fn export_catalog_manifest(
    catalog: &brahmin_core::catalog::AdminCatalog,
    catalog_path: &Path,
    root: &Path,
) -> Result<PathBuf> {
    let (mut manifest, _) = plan::prepare(catalog, None)?;
    let root = root.canonicalize().context("opening the mods directory")?;
    plan::validate_sources(&manifest, &root)?;
    manifest.last_updated = timestamp()?;
    let output = catalog_path.with_file_name(MANIFEST_FILENAME);
    ensure!(
        output != catalog_path,
        "choose a different filename for the private catalog"
    );
    store::write_json(&output, &manifest, true)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use brahmin_core::manifest::Manifest;

    #[test]
    fn queues_a_local_bundle_and_generates_only_selected_mods() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("mods");
        std::fs::create_dir(&root)?;
        std::fs::write(root.join("example.ba2"), b"archive")?;
        std::fs::write(root.join("example.ini"), b"[example]")?;
        let path = dir.path().join("admin_catalog.json");
        let files = BTreeSet::from(["example.ba2".to_owned(), "example.ini".to_owned()]);
        let catalog = add_bundle(&path, &root, &files, "Example Mod", "1.0")?;
        assert!(catalog.mods["example-mod"].shared);
        let manifest: Manifest = store::read_json(&export_manifest(&path, &root)?)?;
        assert_eq!(manifest.mods[0].files.len(), 2);
        assert_eq!(
            manifest.mods[0].files[1].update_policy,
            UpdatePolicy::InstallIfMissing
        );
        let private = BTreeMap::from([("example-mod".to_owned(), false)]);
        save(&path, &root, &private, &BTreeSet::new())?;
        let manifest: Manifest = store::read_json(&export_manifest(&path, &root)?)?;
        assert!(manifest.mods.is_empty());
        Ok(())
    }
}
