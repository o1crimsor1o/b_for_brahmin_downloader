//! The publisher's private catalog and imports from B for Brahmin.
//!
//! [`AdminCatalog`] holds every mod, shared or not, with maintainer notes and local paths. It must
//! never be uploaded to the public folder. The public [`crate::manifest::Manifest`] is generated
//! from it.
//!
//! [`BrahminExport`] is the mod manager's export format. Importing is non-destructive:
//! [`BrahminExport::preview_import`] returns a candidate catalog for review and leaves the current
//! one untouched. Maintainer choices such as sharing and update policies survive a re-import.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    integrity::hash_reader,
    manifest::{Platform, UpdatePolicy, is_relative_path, validate_destinations},
    parallel,
};

/// A mod list exported by the B for Brahmin mod manager. See section 2B of `plan.md`.
#[derive(Debug, Deserialize, Serialize)]
pub struct BrahminExport {
    /// Format version. Only 1 is supported.
    pub schema_version: u32,
    /// Name of the exporting app.
    pub source_app: Option<String>,
    /// Version of the exporting app.
    pub source_app_version: Option<String>,
    /// RFC 3339 time of the export.
    pub exported_at: Option<String>,
    /// Saved profile the export came from. Required by [`BrahminExport::stage_profile`].
    pub profile_name: Option<String>,
    /// Absolute path of the library on the exporting computer.
    pub mods_root_dir: PathBuf,
    /// Exported mods, enabled or not.
    pub mods: Vec<ExportMod>,
}

/// A mod in an export. Missing optional fields keep the catalog's current values.
#[derive(Debug, Deserialize, Serialize)]
pub struct ExportMod {
    /// Stable ID.
    pub id: String,
    /// Name shown to users.
    pub name: String,
    /// Version label.
    pub version: Option<String>,
    /// Whether the mod was enabled in the manager.
    pub enabled: bool,
    /// Position in the load order, lowest first.
    pub load_order: Option<u32>,
    /// INI list the mod's archives load from, such as `sResourceArchive2List`.
    pub ini_list: Option<String>,
    /// Nexus Mods page.
    pub nexusmods_url: Option<String>,
    /// Whether the mod has adult content.
    pub nsfw: Option<bool>,
    /// Free-form tags.
    pub tags: Option<Vec<String>>,
    /// IDs of mods this one needs.
    pub requires: Option<Vec<String>>,
    /// Files that belong to the mod.
    pub files: Vec<ExportFile>,
}

/// A file in an export.
#[derive(Debug, Deserialize, Serialize)]
pub struct ExportFile {
    /// Slash-separated path relative to the library.
    pub relative_path: String,
    /// Install path, when it differs from `relative_path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    /// Type of file. Guessed from the extension when missing.
    pub kind: Option<FileKind>,
}

/// What an exported file is, which decides its default update policy.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    /// A BA2 archive.
    Archive,
    /// A config users may edit.
    Config,
    /// Anything else.
    Other,
}

/// The publisher's private master catalog, `admin_catalog.json`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct AdminCatalog {
    /// Format version. Only 1 is supported.
    pub schema_version: u32,
    /// Every known mod by ID, shared or not.
    pub mods: BTreeMap<String, CatalogMod>,
    /// Private named lists referencing the master catalog by mod ID.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mod_lists: BTreeMap<String, ModList>,
    /// Standalone files published under `extra/`, by destination path.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_files: BTreeMap<String, ExtraFile>,
    /// B-for-Brahmin family apps, keyed by app ID. Once this has an entry, it decides the published `apps`;
    /// unsharing an app removes it from the public catalog.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub apps: BTreeMap<String, CatalogApp>,
}

/// A B for Brahmin family app and its local builds.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct CatalogApp {
    /// Name shown to users.
    pub name: String,
    /// Version label.
    pub version: String,
    /// Project page. Must use `https`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Whether the next publish includes the app.
    pub shared: bool,
    /// One build per platform.
    pub files: Vec<CatalogAppFile>,
}

/// A local app build. `source` is the canonical absolute path it was hashed from.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct CatalogAppFile {
    /// Platform the build runs on.
    pub platform: Platform,
    /// Published file name.
    pub filename: String,
    /// Local file the build is uploaded from.
    pub source: PathBuf,
    /// SHA-256 recorded by `app-set`.
    pub sha256: String,
    /// Size in bytes recorded by `app-set`.
    pub size_bytes: u64,
}

/// A named, ordered selection of mods that becomes a public preset.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ModList {
    /// Name shown to users.
    pub name: String,
    /// Private description. Never published.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// IDs in the order chosen by the maintainer.
    pub mod_ids: Vec<String>,
}

impl AdminCatalog {
    /// Checks every mod list against the catalog.
    ///
    /// # Errors
    ///
    /// Fails when a list has an empty ID or name, or names an unknown or repeated mod.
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

/// A standalone file published under `extra/`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ExtraFile {
    /// Local path relative to the mods directory. Older entries are relative to Data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// SHA-256 recorded when the file was selected.
    pub sha256: String,
    /// Size in bytes recorded when the file was selected.
    pub size_bytes: u64,
}

/// A mod in the private catalog.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct CatalogMod {
    /// Name shown to users.
    pub name: String,
    /// Version label. Required before the mod can be published.
    pub version: Option<String>,
    /// Nexus Mods page.
    pub nexus_url: Option<String>,
    /// Mod author. Kept in the private catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Maintainer notes kept in the private catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// Whether the next publish includes the mod.
    pub shared: bool,
    /// Whether the mod has adult content. `None` when nobody has said.
    pub nsfw: Option<bool>,
    /// Preset IDs recorded on the mod itself. New presets use [`AdminCatalog::mod_lists`].
    pub presets: Vec<String>,
    /// Free-form tags from the mod manager.
    pub tags: Vec<String>,
    /// IDs of mods this one needs.
    pub requires: Vec<String>,
    /// Position in the load order, lowest first.
    pub load_order: Option<u32>,
    /// INI list the mod's archives load from.
    pub ini_list: Option<String>,
    /// Files by install path.
    pub files: BTreeMap<String, CatalogFile>,
}

/// A mod's file in the private catalog.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct CatalogFile {
    /// Library path, when it differs from the install path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// SHA-256 recorded at the last scan.
    pub sha256: String,
    /// Size in bytes recorded at the last scan.
    pub size_bytes: u64,
    /// What an update does with a user's existing copy.
    pub update_policy: UpdatePolicy,
    /// Whether to publish this file when its mod is shared.
    pub upload: bool,
}

/// The result of an import, for review before it is saved.
#[derive(Debug)]
pub struct ImportPreview {
    /// The catalog as it would be after the import.
    pub catalog: AdminCatalog,
    /// IDs of new mods.
    pub added: Vec<String>,
    /// IDs of mods the import changes.
    pub updated: Vec<String>,
    /// IDs of mods the import leaves as they are.
    pub unchanged: Vec<String>,
    /// Export IDs of disabled mods left out because the catalog does not have them yet.
    pub skipped_disabled: Vec<String>,
    /// Mod ID and path of each catalog file that was dropped because it is in neither the export nor
    /// the library.
    pub dropped_files: Vec<(String, String)>,
    /// IDs of mods that stay marked as adult content although the export says otherwise.
    pub kept_nsfw: Vec<String>,
    /// Export mod ID and path of each file missing from the library.
    pub missing_files: Vec<(String, String)>,
    /// Export mod ID and path of each official Bethesda archive left out.
    pub skipped_archives: Vec<(String, String)>,
    /// For each new mod ID, catalog mods that share a filename and may be duplicates.
    pub match_suggestions: BTreeMap<String, Vec<String>>,
    /// Catalog ID for each export mod that was matched by name and file instead of ID.
    pub matched: BTreeMap<String, String>,
}

impl BrahminExport {
    /// Scans the export's files and returns the catalog the import would produce.
    ///
    /// Pass `override_root` when the library is at a different path on this computer. An export mod
    /// updates the catalog mod with the same ID, or else the only one with the same name and a
    /// shared destination. A disabled mod that the catalog does not have is skipped and its files are
    /// not read, because it would not be shared.
    ///
    /// # Errors
    ///
    /// Fails when a schema version is unsupported, an ID is repeated, a name is empty, a path is
    /// unsafe or collides, two mods match one catalog entry, or the library or a file cannot be
    /// read. Missing files are reported in the preview instead.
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
            skipped_disabled: Vec::new(),
            dropped_files: Vec::new(),
            kept_nsfw: Vec::new(),
            missing_files: Vec::new(),
            skipped_archives: Vec::new(),
            match_suggestions: BTreeMap::new(),
            matched: BTreeMap::new(),
        };
        let mut targets = HashSet::new();
        let mut merges = Vec::new();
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
            } else if entry.enabled {
                entry.id.as_str()
            } else {
                preview.skipped_disabled.push(entry.id.clone());
                continue;
            };
            ensure!(
                targets.insert(target),
                "multiple imported mods match {target:?}"
            );
            merges.push((entry, target));
        }

        let paths: Vec<_> = merges
            .iter()
            .flat_map(|(entry, _)| &entry.files)
            .filter(|file| !is_base_archive(file.destination()))
            .map(|file| file.relative_path.as_str())
            .collect();
        let scans = parallel::try_map(&paths, |path| scan_file(&root, path))?;
        let scans: HashMap<_, _> = paths.into_iter().zip(scans).collect();
        for (entry, target) in merges {
            preview.merge_mod(catalog, &scans, entry, target);
        }
        // Only a library that holds every exported file is trusted to show what is gone. In an
        // incomplete or wrong folder, everything else would look gone and the catalog would empty.
        if !scans.is_empty() && preview.missing_files.is_empty() {
            preview.drop_vanished_files(&root)?;
        }
        Ok(preview)
    }
}

/// How an imported profile changes its preset.
pub struct PresetChange {
    /// Preset name.
    pub name: String,
    /// IDs of mods joining the preset.
    pub added: Vec<String>,
    /// IDs of mods leaving the preset.
    pub removed: Vec<String>,
    /// Resulting membership, in load order.
    pub order: Vec<String>,
}

impl BrahminExport {
    /// Adds or updates the preset for this export's profile in a preview.
    ///
    /// The preset is matched by name, ignoring letter case. Its members become the enabled mods in
    /// load order. Newly added mods without a version get `Unknown`, because a published mod needs
    /// one.
    ///
    /// # Errors
    ///
    /// Fails when the export has no profile name or the resulting mod lists are invalid.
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
            // "all" is the built-in preset, so a profile that happens to be named like it gets its
            // own ID.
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
    /// Checks that the files selected for publishing can be installed side by side.
    ///
    /// Call after resolving suggested matches and choosing which entries to share.
    ///
    /// # Errors
    ///
    /// Fails when two selected files collide.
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

    /// Removes files from the candidate catalog whose library file is gone.
    ///
    /// A mod update often renames its archive. The old entry could never be published again and would
    /// stop every later publish. The mod's record stays, even without files.
    ///
    /// # Errors
    ///
    /// Fails when the library cannot be read.
    fn drop_vanished_files(&mut self, root: &Path) -> Result<()> {
        for (id, entry) in &mut self.catalog.mods {
            let mut vanished = Vec::new();
            for (name, file) in &entry.files {
                let path = root.join(file.source.as_deref().unwrap_or(name));
                if !path
                    .try_exists()
                    .with_context(|| format!("checking {path:?}"))?
                {
                    vanished.push(name.clone());
                }
            }
            if vanished.is_empty() {
                continue;
            }
            for name in vanished {
                entry.files.remove(&name);
                self.dropped_files.push((id.clone(), name));
            }
            self.unchanged.retain(|unchanged| unchanged != id);
            if !self.added.contains(id) && !self.updated.contains(id) {
                self.updated.push(id.clone());
            }
        }
        Ok(())
    }

    /// Merges one export mod into the candidate catalog under the ID `target`.
    ///
    /// `scans` holds the result of [`scan_file`] by library path. A path without one counts as
    /// missing.
    fn merge_mod(
        &mut self,
        catalog: &AdminCatalog,
        scans: &HashMap<&str, Option<(String, u64)>>,
        entry: &ExportMod,
        target: &str,
    ) {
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
        // A mod matched by name keeps the maintainer's spelling. One matched by ID follows the
        // manager.
        if existing.is_none() || target == entry.id {
            merged.name.clone_from(&entry.name);
        }
        merge_text(&mut merged.version, &entry.version);
        merge_text(&mut merged.nexus_url, &entry.nexusmods_url);
        merge_text(&mut merged.ini_list, &entry.ini_list);
        // Publishing adult content as safe is the worse mistake, so only the maintainer can clear
        // the mark.
        if entry.nsfw == Some(false) && merged.nsfw == Some(true) {
            self.kept_nsfw.push(target.to_owned());
        } else {
            merged.nsfw = entry.nsfw.or(merged.nsfw);
        }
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

            let Some((sha256, size_bytes)) =
                scans.get(file.relative_path.as_str()).cloned().flatten()
            else {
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
    }
}

/// Replaces `current` with an imported value unless that value is missing or blank.
fn merge_text(current: &mut Option<String>, imported: &Option<String>) {
    if let Some(value) = imported.as_ref().filter(|value| !value.trim().is_empty()) {
        *current = Some(value.clone());
    }
}

/// Returns whether a path is an official Bethesda archive, which must not be redistributed.
fn is_base_archive(path: &str) -> bool {
    let basename = path
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    basename.starts_with("seventysix") && basename.ends_with(".ba2")
}

/// Hashes a library file. `root` must be canonical. Returns `None` when the file does not exist.
///
/// # Errors
///
/// Fails when the file cannot be read, is not a regular file, or resolves outside `root`.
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
    /// Returns the install path.
    fn destination(&self) -> &str {
        self.destination.as_deref().unwrap_or(&self.relative_path)
    }

    /// Returns the update policy for a file that is new to the catalog.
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

    /// A renamed archive replaces the old entry, a file kept by hand stays, and nothing is dropped
    /// while the library is incomplete.
    #[test]
    fn reimport_drops_files_that_left_the_library() -> Result<()> {
        let root = tempfile::tempdir()?;
        let export = |file: &str| -> Result<BrahminExport> {
            Ok(serde_json::from_value(serde_json::json!({
                "schema_version": 1,
                "mods_root_dir": root.path(),
                "mods": [{
                    "id": "example", "name": "Example", "enabled": true,
                    "files": [{"relative_path": file}]
                }]
            }))?)
        };
        for name in ["v1.ba2", "manual.ba2"] {
            fs::write(root.path().join(name), name)?;
        }
        let empty = serde_json::from_value(serde_json::json!({"schema_version": 1, "mods": {}}))?;
        let mut catalog = export("v1.ba2")?.preview_import(&empty, None)?.catalog;
        let entry = catalog.mods.get_mut("example").unwrap();
        entry
            .files
            .insert("manual.ba2".into(), entry.files["v1.ba2"].clone());
        fs::remove_file(root.path().join("v1.ba2"))?;

        let incomplete = export("v2.ba2")?.preview_import(&catalog, None)?;
        assert_eq!(incomplete.missing_files.len(), 1);
        assert!(incomplete.dropped_files.is_empty());

        let mut nothing_to_check = export("v2.ba2")?;
        nothing_to_check.mods.clear();
        let unproven = nothing_to_check.preview_import(&catalog, None)?;
        assert!(unproven.dropped_files.is_empty());

        fs::write(root.path().join("v2.ba2"), b"v2")?;
        let updated = export("v2.ba2")?.preview_import(&catalog, None)?;
        assert_eq!(
            updated.dropped_files,
            [("example".to_owned(), "v1.ba2".to_owned())]
        );
        assert_eq!(updated.updated, ["example"]);
        assert!(
            updated.catalog.mods["example"]
                .files
                .keys()
                .eq(["manual.ba2", "v2.ba2"])
        );
        Ok(())
    }

    /// A re-import keeps sharing, links, update policies, and adult-content marks. Bethesda archives
    /// and disabled mods that are new to the catalog are left out.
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

        export.mods[0].nsfw = Some(true);
        let marked = export.preview_import(&catalog, None)?.catalog;
        assert_eq!(marked.mods["example"].nsfw, Some(true));
        export.mods[0].nsfw = Some(false);
        let cleared = export.preview_import(&marked, None)?;
        assert_eq!(cleared.kept_nsfw, ["example"]);
        assert_eq!(cleared.catalog.mods["example"].nsfw, Some(true));

        export.mods[0].enabled = false;
        assert!(
            export
                .preview_import(&catalog, None)?
                .skipped_disabled
                .is_empty()
        );
        let skipped = export.preview_import(&empty, None)?;
        assert_eq!(skipped.skipped_disabled, ["example"]);
        assert!(skipped.catalog.mods.is_empty());
        Ok(())
    }
}
