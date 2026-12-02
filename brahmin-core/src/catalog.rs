use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    integrity::hash_reader,
    manifest::{Platform, UpdatePolicy, is_relative_path, validate_destinations},
};

#[derive(Debug, Deserialize, Serialize)]
pub struct BrahminExport {
    pub schema_version: u32,
    pub source_app: Option<String>,
    pub source_app_version: Option<String>,
    pub exported_at: Option<String>,
    pub profile_name: Option<String>,
    pub mods_root_dir: PathBuf,
    pub mods: Vec<ExportMod>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ExportMod {
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    pub enabled: bool,
    pub load_order: Option<u32>,
    pub ini_list: Option<String>,
    pub nexusmods_url: Option<String>,
    pub nsfw: Option<bool>,
    pub tags: Option<Vec<String>>,
    pub requires: Option<Vec<String>>,
    pub files: Vec<ExportFile>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ExportFile {
    pub relative_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    pub kind: Option<FileKind>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    Archive,
    Config,
    Other,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct AdminCatalog {
    pub schema_version: u32,
    pub mods: BTreeMap<String, CatalogMod>,
    /// Private named lists referencing the master catalog by mod ID.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mod_lists: BTreeMap<String, ModList>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_files: BTreeMap<String, ExtraFile>,
    /// B-for-Brahmin family apps, keyed by app ID. Once this has an entry, it decides the published `apps`;
    /// unsharing an app removes it from the public catalog.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub apps: BTreeMap<String, CatalogApp>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct CatalogApp {
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub shared: bool,
    pub files: Vec<CatalogAppFile>,
}

/// A local app build. `source` is the canonical absolute path it was hashed from.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct CatalogAppFile {
    pub platform: Platform,
    pub filename: String,
    pub source: PathBuf,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ModList {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// IDs in the order chosen by the maintainer.
    pub mod_ids: Vec<String>,
}

impl AdminCatalog {
    pub fn validate_mod_lists(&self) -> Result<()> {
        for (id, list) in &self.mod_lists {
            ensure!(!id.trim().is_empty(), "empty mod list ID");
            ensure!(
                !list.name.trim().is_empty(),
                "empty name for mod list {id:?}"
            );
            let mut seen = HashSet::new();
            for mod_id in &list.mod_ids {
                ensure!(
                    self.mods.contains_key(mod_id),
                    "unknown mod ID {mod_id:?} in mod list {id:?}"
                );
                ensure!(
                    seen.insert(mod_id),
                    "duplicate mod ID {mod_id:?} in mod list {id:?}"
                );
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ExtraFile {
    /// Local path relative to the mods directory. Older entries are relative to Data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct CatalogMod {
    pub name: String,
    pub version: Option<String>,
    pub nexus_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Maintainer notes kept in the private catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    pub shared: bool,
    pub nsfw: Option<bool>,
    pub presets: Vec<String>,
    pub tags: Vec<String>,
    pub requires: Vec<String>,
    pub load_order: Option<u32>,
    pub ini_list: Option<String>,
    pub files: BTreeMap<String, CatalogFile>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct CatalogFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub sha256: String,
    pub size_bytes: u64,
    pub update_policy: UpdatePolicy,
    pub upload: bool,
}

#[derive(Debug)]
pub struct ImportPreview {
    pub catalog: AdminCatalog,
    pub added: Vec<String>,
    pub updated: Vec<String>,
    pub unchanged: Vec<String>,
    pub missing_files: Vec<(String, String)>,
    pub skipped_archives: Vec<(String, String)>,
    pub match_suggestions: BTreeMap<String, Vec<String>>,
    pub matched: BTreeMap<String, String>,
}

impl BrahminExport {
    pub fn preview_import(
        &self,
        catalog: &AdminCatalog,
        override_root: Option<&Path>,
    ) -> Result<ImportPreview> {
        ensure!(
            self.schema_version == 1,
            "unsupported export schema version"
        );
        ensure!(
            catalog.schema_version == 1,
            "unsupported catalog schema version"
        );
        ensure!(
            !self.mods_root_dir.as_os_str().is_empty(),
            "empty mods_root_dir"
        );
        let mut ids = HashSet::new();
        for entry in &self.mods {
            ensure!(!entry.id.trim().is_empty(), "empty mod ID");
            ensure!(ids.insert(&entry.id), "duplicate mod ID {:?}", entry.id);
            ensure!(
                !entry.name.trim().is_empty(),
                "empty name for {:?}",
                entry.id
            );
            for file in &entry.files {
                ensure!(
                    is_relative_path(&file.relative_path) && is_relative_path(file.destination()),
                    "invalid export path {:?} in {:?}",
                    file.relative_path,
                    entry.id
                );
            }
            validate_destinations(entry.files.iter().filter_map(|file| {
                (!is_base_archive(file.destination()))
                    .then_some((entry.id.as_str(), file.destination()))
            }))?;
        }

        let root = override_root.unwrap_or(&self.mods_root_dir);
        let root = root
            .canonicalize()
            .with_context(|| format!("opening mods root {root:?}"))?;
        ensure!(root.is_dir(), "mods root {root:?} must be a directory");

        let mut preview = ImportPreview {
            catalog: catalog.clone(),
            added: Vec::new(),
            updated: Vec::new(),
            unchanged: Vec::new(),
            missing_files: Vec::new(),
            skipped_archives: Vec::new(),
            match_suggestions: BTreeMap::new(),
            matched: BTreeMap::new(),
        };
        let mut targets = HashSet::new();
        for entry in &self.mods {
            let mut matching = catalog.mods.iter().filter(|(_, candidate)| {
                candidate.name.eq_ignore_ascii_case(&entry.name)
                    && entry.files.iter().any(|file| {
                        candidate
                            .files
                            .keys()
                            .any(|path| path.eq_ignore_ascii_case(file.destination()))
                    })
            });
            let target = if catalog.mods.contains_key(&entry.id) {
                entry.id.as_str()
            } else if let Some((id, _)) = matching.next()
                && matching.next().is_none()
            {
                preview.matched.insert(entry.id.clone(), id.clone());
                id.as_str()
            } else {
                entry.id.as_str()
            };
            ensure!(
                targets.insert(target),
                "multiple imported mods match {target:?}"
            );
            preview.merge_mod(catalog, &root, entry, target)?;
        }
        Ok(preview)
    }
}

pub struct PresetChange {
    pub name: String,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub order: Vec<String>,
}

impl BrahminExport {
    pub fn stage_profile(&self, preview: &mut ImportPreview) -> Result<PresetChange> {
        let name = self
            .profile_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .context("The export does not contain a profile name.")?;
        let id = preview
            .catalog
            .mod_lists
            .iter()
            .find(|(id, list)| id.as_str() != "all" && list.name.eq_ignore_ascii_case(name))
            .map(|(id, _)| id.clone())
            .unwrap_or_else(|| {
                let base = format!(
                    "profile-{}",
                    name.to_lowercase()
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join("-")
                );
                let mut id = base.clone();
                let mut number = 2;
                while preview.catalog.mod_lists.contains_key(&id) {
                    id = format!("{base}-{number}");
                    number += 1;
                }
                id
            });
        let mut enabled: Vec<_> = self
            .mods
            .iter()
            .filter(|mod_entry| mod_entry.enabled)
            .collect();
        enabled.sort_by_key(|entry| entry.load_order.unwrap_or(u32::MAX));
        let order: Vec<_> = enabled
            .into_iter()
            .map(|entry| preview.matched.get(&entry.id).unwrap_or(&entry.id).clone())
            .collect();
        for id in &preview.added {
            if let Some(entry) = preview.catalog.mods.get_mut(id) {
                entry.version.get_or_insert_with(|| "Unknown".to_owned());
            }
        }
        let list = preview
            .catalog
            .mod_lists
            .entry(id)
            .or_insert_with(|| ModList {
                name: name.to_owned(),
                description: None,
                mod_ids: Vec::new(),
            });
        let added = order
            .iter()
            .filter(|id| !list.mod_ids.contains(id))
            .cloned()
            .collect();
        let removed = list
            .mod_ids
            .iter()
            .filter(|id| !order.contains(id))
            .cloned()
            .collect();
        list.mod_ids.clone_from(&order);
        let name = list.name.clone();
        preview.catalog.validate_mod_lists()?;
        Ok(PresetChange {
            name,
            added,
            removed,
            order,
        })
    }
}

impl ImportPreview {
    /// Call after resolving suggested matches and choosing which entries to share.
    pub fn validate_shared_destinations(&self) -> Result<()> {
        validate_destinations(
            self.catalog
                .mods
                .iter()
                .filter(|(_, entry)| entry.shared)
                .flat_map(|(id, entry)| {
                    entry.files.iter().filter_map(move |(name, file)| {
                        file.upload.then_some((id.as_str(), name.as_str()))
                    })
                }),
        )
    }

    fn merge_mod(
        &mut self,
        catalog: &AdminCatalog,
        root: &Path,
        entry: &ExportMod,
        target: &str,
    ) -> Result<()> {
        let existing = catalog.mods.get(target);
        let mut merged = existing.cloned().unwrap_or_else(|| CatalogMod {
            name: entry.name.clone(),
            version: None,
            nexus_url: None,
            author: None,
            notes: None,
            shared: entry.enabled,
            nsfw: None,
            presets: Vec::new(),
            tags: Vec::new(),
            requires: Vec::new(),
            load_order: None,
            ini_list: None,
            files: BTreeMap::new(),
        });
        if existing.is_none() || target == entry.id {
            merged.name.clone_from(&entry.name);
        }
        merge_text(&mut merged.version, &entry.version);
        merge_text(&mut merged.nexus_url, &entry.nexusmods_url);
        merge_text(&mut merged.ini_list, &entry.ini_list);
        merged.nsfw = entry.nsfw.or(merged.nsfw);
        merged.load_order = entry.load_order.or(merged.load_order);
        if let Some(tags) = &entry.tags {
            merged.tags.clone_from(tags);
        }
        if let Some(requires) = &entry.requires {
            merged.requires.clone_from(requires);
        }

        let mut suggestions = HashSet::new();
        for file in &entry.files {
            let name = file.destination();
            if is_base_archive(name) {
                self.skipped_archives
                    .push((entry.id.clone(), name.to_owned()));
                continue;
            }
            let key = name.to_lowercase();
            if existing.is_none() {
                for (id, candidate) in &catalog.mods {
                    if candidate
                        .files
                        .keys()
                        .any(|name| name.to_lowercase() == key)
                    {
                        suggestions.insert(id.clone());
                    }
                }
            }

            let Some((sha256, size_bytes)) = scan_file(root, &file.relative_path)? else {
                self.missing_files
                    .push((entry.id.clone(), file.relative_path.clone()));
                continue;
            };
            let previous = merged
                .files
                .keys()
                .find(|name| name.to_lowercase() == key)
                .cloned();
            let previous = previous.and_then(|name| merged.files.remove(&name));
            merged.files.insert(
                name.to_owned(),
                CatalogFile {
                    source: (name != file.relative_path).then(|| file.relative_path.clone()),
                    sha256,
                    size_bytes,
                    update_policy: previous
                        .as_ref()
                        .map_or_else(|| file.default_policy(), |file| file.update_policy),
                    upload: previous.is_none_or(|file| file.upload),
                },
            );
        }

        if !suggestions.is_empty() {
            let mut suggestions: Vec<_> = suggestions.into_iter().collect();
            suggestions.sort();
            self.match_suggestions.insert(entry.id.clone(), suggestions);
        }

        match existing {
            None => self.added.push(target.to_owned()),
            Some(existing) if existing == &merged => self.unchanged.push(target.to_owned()),
            Some(_) => self.updated.push(target.to_owned()),
        }
        self.catalog.mods.insert(target.to_owned(), merged);
        Ok(())
    }
}

fn merge_text(current: &mut Option<String>, imported: &Option<String>) {
    if let Some(value) = imported.as_ref().filter(|value| !value.trim().is_empty()) {
        *current = Some(value.clone());
    }
}

fn is_base_archive(path: &str) -> bool {
    let basename = path
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    basename.starts_with("seventysix") && basename.ends_with(".ba2")
}

fn scan_file(root: &Path, relative: &str) -> Result<Option<(String, u64)>> {
    let path = root.join(relative);
    let canonical = match path.canonicalize() {
        Ok(canonical) => canonical,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("resolving {path:?}")),
    };
    ensure!(
        canonical.starts_with(root),
        "file {relative:?} resolves outside the mods root"
    );
    ensure!(
        fs::metadata(&canonical)?.is_file(),
        "expected a regular file at {path:?}"
    );
    let file = File::open(canonical).with_context(|| format!("opening {path:?}"))?;
    Ok(Some(
        hash_reader(file).with_context(|| format!("hashing {path:?}"))?,
    ))
}

impl ExportFile {
    fn destination(&self) -> &str {
        self.destination.as_deref().unwrap_or(&self.relative_path)
    }

    fn default_policy(&self) -> UpdatePolicy {
        let config = match self.kind {
            Some(FileKind::Config) => true,
            Some(FileKind::Archive | FileKind::Other) => false,
            None => Path::new(&self.relative_path)
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| {
                    extension.eq_ignore_ascii_case("json") || extension.eq_ignore_ascii_case("ini")
                }),
        };
        if config {
            UpdatePolicy::InstallIfMissing
        } else {
            UpdatePolicy::Overwrite
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reimport_keeps_private_mods_and_file_overrides() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::write(root.path().join("settings.ini"), b"settings")?;
        let mut export = BrahminExport {
            schema_version: 1,
            source_app: None,
            source_app_version: None,
            exported_at: None,
            profile_name: None,
            mods_root_dir: root.path().to_owned(),
            mods: vec![ExportMod {
                id: "example".into(),
                name: "Example".into(),
                version: None,
                enabled: true,
                load_order: None,
                ini_list: None,
                nexusmods_url: None,
                nsfw: None,
                tags: None,
                requires: None,
                files: vec![
                    ExportFile {
                        relative_path: "settings.ini".into(),
                        kind: None,
                        destination: None,
                    },
                    ExportFile {
                        relative_path: "SeventySix - Textures.ba2".into(),
                        kind: None,
                        destination: None,
                    },
                ],
            }],
        };
        let empty = AdminCatalog {
            schema_version: 1,
            mods: BTreeMap::new(),
            extra_files: BTreeMap::new(),
            apps: BTreeMap::new(),
            mod_lists: BTreeMap::new(),
        };
        let initial = export.preview_import(&empty, None)?;
        assert_eq!(initial.skipped_archives.len(), 1);
        assert_eq!(
            initial.catalog.mods["example"].files["settings.ini"].update_policy,
            UpdatePolicy::InstallIfMissing
        );

        let mut catalog = initial.catalog;
        let entry = catalog.mods.get_mut("example").unwrap();
        entry.shared = false;
        entry.nexus_url = Some("https://example.com/mod".into());
        entry.files.get_mut("settings.ini").unwrap().update_policy = UpdatePolicy::Overwrite;
        export.mods[0].files[0].kind = Some(FileKind::Config);
        let reimport = export.preview_import(&catalog, None)?;
        assert_eq!(reimport.unchanged, ["example"]);
        assert_eq!(reimport.catalog.mods, catalog.mods);
        Ok(())
    }
}
