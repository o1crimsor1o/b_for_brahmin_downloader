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
#[derive(Clone)]
pub struct UploadMod {
    pub shared: bool,
    pub files: BTreeMap<String, bool>,
}

#[cfg(any(feature = "tui", feature = "gui", test))]
impl From<&CatalogMod> for UploadMod {
    fn from(entry: &CatalogMod) -> Self {
        Self {
            shared: entry.shared,
            files: entry
                .files
                .iter()
                .map(|(path, file)| (path.clone(), file.upload))
                .collect(),
        }
    }
}

#[cfg(any(feature = "tui", feature = "gui", test))]
pub fn save(
    catalog_path: &Path,
    root: &Path,
    mods: &BTreeMap<String, UploadMod>,
    extras: &BTreeSet<String>,
) -> Result<AdminCatalog> {
    let _lock = store::lock_catalog(catalog_path)?;
    let mut catalog = store::load_or_create_catalog(catalog_path)?;
    for (id, selected) in mods {
        let entry = catalog
            .mods
            .get_mut(id)
            .with_context(|| format!("mod {id:?} was removed; reopen the picker"))?;
        entry.shared = selected.shared;
        for (path, upload) in &selected.files {
            let file = entry.files.get_mut(path).with_context(|| {
                format!("file {path:?} in mod {id:?} was removed; reopen the picker")
            })?;
            file.upload = *upload;
        }
    }
    extra::apply_selection(&mut catalog, catalog_path, root, extras)?;
    validation(&catalog)?;
    store::save_catalog(catalog_path, &catalog)?;
    Ok(catalog)
}

#[cfg(any(feature = "tui", feature = "gui", test))]
pub struct ModEdit<'a> {
    pub existing_id: Option<&'a str>,
    pub name: &'a str,
    pub version: &'a str,
    pub nexus_url: &'a str,
    pub files: &'a BTreeSet<String>,
}

#[cfg(any(feature = "tui", feature = "gui", test))]
pub fn save_mod(catalog_path: &Path, root: &Path, edit: ModEdit<'_>) -> Result<AdminCatalog> {
    let name = edit.name.trim();
    let version = edit.version.trim();
    let nexus_url = edit.nexus_url.trim();
    ensure!(!name.is_empty(), "Enter a mod name.");
    ensure!(
        edit.existing_id.is_some() || !version.is_empty(),
        "Enter a mod version."
    );
    ensure!(
        edit.existing_id.is_some() || !edit.files.is_empty(),
        "Select at least one mod file."
    );
    let _lock = store::lock_catalog(catalog_path)?;
    let mut catalog = store::load_or_create_catalog(catalog_path)?;
    let id = if let Some(id) = edit.existing_id {
        ensure!(
            catalog.mods.contains_key(id),
            "Mod {id:?} was removed. Reopen the editor."
        );
        id.to_owned()
    } else {
        let id = name
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("-");
        ensure!(
            !catalog.mods.keys().any(|key| key.eq_ignore_ascii_case(&id)),
            "A mod with ID {id:?} already exists. Use Edit mod to update it."
        );
        id
    };
    let entry = catalog.mods.entry(id).or_insert_with(|| CatalogMod {
        name: String::new(),
        version: None,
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
        files: BTreeMap::new(),
    });
    entry.name = name.to_owned();
    entry.version = (!version.is_empty()).then(|| version.to_owned());
    entry.nexus_url = (!nexus_url.is_empty()).then(|| nexus_url.to_owned());
    for (path, file) in &mut entry.files {
        file.upload = edit.files.contains(path);
    }

    let mut new_files = edit
        .files
        .iter()
        .filter(|path| !entry.files.contains_key(*path))
        .peekable();
    if new_files.peek().is_some() {
        let root = root.canonicalize().context("opening the mods directory")?;
        let private_catalog = catalog_path.canonicalize().ok();
        let catalog_lock = store::catalog_lock_path(catalog_path).canonicalize().ok();
        let mut attachments = Vec::new();
        for path in new_files {
            let (source, file) = extra::scan(&root, path)?;
            ensure!(
                private_catalog.as_ref() != Some(&source) && catalog_lock.as_ref() != Some(&source),
                "The private admin catalog and its lock cannot be shared."
            );
            let is_config = Path::new(path)
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("ini") || ext.eq_ignore_ascii_case("json")
                });
            attachments.push((
                path.clone(),
                CatalogFile {
                    source: None,
                    sha256: file.sha256,
                    size_bytes: file.size_bytes,
                    upload: true,
                    update_policy: if is_config {
                        UpdatePolicy::InstallIfMissing
                    } else {
                        UpdatePolicy::Overwrite
                    },
                },
            ));
        }
        entry.files.extend(attachments);
    }
    ensure!(
        !entry.shared || edit.files.is_empty() || !version.is_empty(),
        "Enter a version for the selected mod files."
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
    plan::validate_sources(catalog, &manifest, &root)?;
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
    fn edits_an_existing_mod_and_exports_selected_attachments() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("mods");
        std::fs::create_dir(&root)?;
        std::fs::write(root.join("example.ba2"), b"archive")?;
        std::fs::write(root.join("example.ini"), b"[example]")?;
        let path = dir.path().join("admin_catalog.json");
        let files = BTreeSet::from(["example.ba2".to_owned(), "example.ini".to_owned()]);
        let catalog = save_mod(
            &path,
            &root,
            ModEdit {
                existing_id: None,
                name: "Example Mod",
                version: "1.0",
                nexus_url: "",
                files: &files,
            },
        )?;
        assert!(catalog.mods["example-mod"].shared);
        let manifest: Manifest = store::read_json(&export_manifest(&path, &root)?)?;
        assert_eq!(manifest.mods[0].files.len(), 2);
        assert_eq!(
            manifest.mods[0].files[1].update_policy,
            UpdatePolicy::InstallIfMissing
        );
        std::fs::write(root.join("readme.txt"), "notes")?;
        let mut files = files;
        files.insert("readme.txt".into());
        let catalog = save_mod(
            &path,
            &root,
            ModEdit {
                existing_id: Some("example-mod"),
                name: "Renamed Mod",
                version: "2.0",
                nexus_url: "https://www.nexusmods.com/fallout76/mods/123",
                files: &files,
            },
        )?;
        let manifest: Manifest = store::read_json(&export_manifest(&path, &root)?)?;
        let entry = &manifest.mods[0];
        assert_eq!(entry.id, "example-mod");
        assert_eq!(entry.version, "2.0");
        assert_eq!(
            entry.nexus_url.as_deref(),
            Some("https://www.nexusmods.com/fallout76/mods/123")
        );
        assert!(entry.files.iter().any(|file| file.filename == "readme.txt"));
        let mut disabled = UploadMod::from(&catalog.mods["example-mod"]);
        disabled.shared = false;
        let private = BTreeMap::from([("example-mod".to_owned(), disabled)]);
        save(&path, &root, &private, &BTreeSet::new())?;
        let manifest: Manifest = store::read_json(&export_manifest(&path, &root)?)?;
        assert!(manifest.mods.is_empty());
        Ok(())
    }
}
