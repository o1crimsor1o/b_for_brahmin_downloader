use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    path::Path,
};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    catalog::AdminCatalog,
    integrity::hash_reader,
    manifest::{Manifest, ManifestFile, Mod, Preset, is_relative_path, validate_destinations},
};

use crate::extra;

pub fn show(catalog: &AdminCatalog, mods_root: &Path, previous: Option<Manifest>) -> Result<()> {
    let root = mods_root
        .canonicalize()
        .context("opening local mods root")?;
    let extras = extra::prepare(catalog, mods_root)?;
    let candidate = prepare(catalog, previous.as_ref())?;
    validate_sources(catalog, &candidate, &root)?;
    let previous_files = previous.as_ref().map(published_files).unwrap_or_default();
    let published_paths: BTreeSet<_> = previous_files
        .values()
        .map(|file| file.path.as_str())
        .collect();
    let candidate_paths: BTreeSet<_> = candidate
        .mods
        .iter()
        .flat_map(|entry| entry.files.iter().map(|file| file.path.as_str()))
        .chain(
            candidate
                .apps
                .iter()
                .flat_map(|app| app.files.iter().map(|file| file.file.path.as_str())),
        )
        .collect();
    let (mut added, mut replaced, mut removed) = (0, 0, 0);
    let mut bytes = 0_u64;
    let mut actions = Vec::new();
    for entry in &candidate.mods {
        for file in &entry.files {
            if published_paths.contains(file.path.as_str()) {
                continue;
            }
            let action =
                if previous_files.contains_key(&(entry.id.as_str(), file.filename.as_str())) {
                    replaced += 1;
                    "Replace"
                } else {
                    added += 1;
                    "Upload"
                };
            bytes = bytes
                .checked_add(file.size_bytes)
                .context("total upload size overflow")?;
            actions.push((action, file.path.as_str()));
        }
    }
    for file in previous_files.values() {
        if !candidate_paths.contains(file.path.as_str()) {
            removed += 1;
            actions.push(("Remove from catalog", file.path.as_str()));
        }
    }

    println!("{added} new, {replaced} replaced, {removed} removed, {bytes} bytes to upload");
    for (action, path) in actions {
        println!("  {action} {path:?}");
    }
    for file in extras {
        println!(
            "  Verify or upload {:?} ({} bytes)",
            file.remote_path, file.size_bytes
        );
    }
    Ok(())
}

/// Published mod files keyed by mod ID and install filename.
pub fn published_files(manifest: &Manifest) -> BTreeMap<(&str, &str), &ManifestFile> {
    manifest
        .mods
        .iter()
        .flat_map(|entry| {
            entry
                .files
                .iter()
                .map(move |file| ((entry.id.as_str(), file.filename.as_str()), file))
        })
        .collect()
}

/// New and changed files get a path named by their SHA-256, so an upload never
/// overwrites a file that the live catalog references.
pub fn remote_path(sha256: &str, filename: &str) -> String {
    format!("mods/{}/{filename}", sha256.to_ascii_lowercase())
}

pub fn source_path<'a>(catalog: &'a AdminCatalog, id: &str, filename: &'a str) -> Result<&'a str> {
    let file = catalog
        .mods
        .get(id)
        .and_then(|entry| entry.files.get(filename))
        .with_context(|| format!("Missing local source for {id:?}/{filename}"))?;
    let path = file.source.as_deref().unwrap_or(filename);
    ensure!(is_relative_path(path), "Invalid local source path {path:?}");
    Ok(path)
}

pub fn validate_sources(catalog: &AdminCatalog, manifest: &Manifest, root: &Path) -> Result<()> {
    ensure!(root.is_dir(), "local mods root must be a directory");
    for entry in &manifest.mods {
        for file in &entry.files {
            let path = root.join(source_path(catalog, &entry.id, &file.filename)?);
            let source = path
                .canonicalize()
                .with_context(|| format!("resolving source {path:?}"))?;
            ensure!(
                source.starts_with(root),
                "source {path:?} resolves outside the mods root"
            );
            ensure!(
                source.metadata()?.is_file(),
                "source {path:?} must be a regular file"
            );
            let source = File::open(source).with_context(|| format!("opening {path:?}"))?;
            let (sha256, size) =
                hash_reader(source).with_context(|| format!("hashing {path:?}"))?;
            ensure!(
                sha256.eq_ignore_ascii_case(&file.sha256) && size == file.size_bytes,
                "source {path:?} changed since import; re-import the catalog before planning"
            );
        }
    }
    Ok(())
}

/// Builds the public manifest from the catalog selection. Files whose content
/// is unchanged since `previous` keep their published path.
pub fn prepare(catalog: &AdminCatalog, previous: Option<&Manifest>) -> Result<Manifest> {
    ensure!(
        catalog.schema_version == 1,
        "unsupported catalog schema version"
    );
    catalog.validate_mod_lists()?;
    if let Some(previous) = previous {
        previous.validate()?;
        validate_remote_paths(previous)?;
    }
    let published = previous.map(published_files).unwrap_or_default();
    let mut mods = Vec::new();
    for (id, entry) in catalog.mods.iter().filter(|(_, entry)| entry.shared) {
        let files: Vec<_> = entry
            .files
            .iter()
            .filter(|(_, file)| file.upload)
            .map(|(filename, file)| {
                let path = published
                    .get(&(id.as_str(), filename.as_str()))
                    .filter(|old| {
                        old.size_bytes == file.size_bytes
                            && old.sha256.eq_ignore_ascii_case(&file.sha256)
                    })
                    .map_or_else(
                        || remote_path(&file.sha256, filename),
                        |old| old.path.clone(),
                    );
                ManifestFile {
                    filename: filename.clone(),
                    path,
                    sha256: file.sha256.clone(),
                    size_bytes: file.size_bytes,
                    update_policy: file.update_policy,
                }
            })
            .collect();
        if files.is_empty() {
            continue;
        }
        let version = entry
            .version
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .with_context(|| format!("shared mod {id:?} needs a version"))?;
        mods.push(Mod {
            id: id.clone(),
            name: entry.name.clone(),
            version: version.to_owned(),
            nexus_url: entry.nexus_url.clone(),
            nsfw: entry.nsfw.unwrap_or(false),
            presets: entry.presets.clone(),
            requires: entry.requires.clone(),
            files,
        });
    }
    let previous_presets = previous.map_or(&[][..], |previous| &previous.presets);
    let mut presets = catalog_presets(catalog, mods.iter().map(|entry| entry.id.as_str()));
    retain_legacy_presets(&mut presets, previous_presets);
    let candidate = Manifest {
        schema_version: 1,
        last_updated: String::new(),
        apps: previous
            .map(|previous| previous.apps.clone())
            .unwrap_or_default(),
        presets,
        mods,
    };
    candidate.validate()?;
    validate_remote_paths(&candidate)?;
    Ok(candidate)
}

pub fn catalog_presets<'a>(
    catalog: &AdminCatalog,
    public_ids: impl IntoIterator<Item = &'a str>,
) -> Vec<Preset> {
    let public_ids: BTreeSet<_> = public_ids.into_iter().collect();
    let mut presets = vec![Preset {
        id: "all".into(),
        label: "ALL".into(),
        mod_ids: None,
    }];
    for (id, list) in &catalog.mod_lists {
        let members: Vec<_> = list
            .mod_ids
            .iter()
            .filter(|id| public_ids.contains(id.as_str()))
            .cloned()
            .collect();
        let preset = Preset {
            id: id.clone(),
            label: list.name.clone(),
            mod_ids: Some(members),
        };
        if id == "all" {
            presets[0] = preset;
        } else {
            presets.push(preset);
        }
    }
    presets
}

pub fn retain_legacy_presets(presets: &mut Vec<Preset>, previous: &[Preset]) {
    for preset in previous {
        if preset.mod_ids.is_none() && !presets.iter().any(|entry| entry.id == preset.id) {
            presets.push(preset.clone());
        }
    }
}

pub fn validate_remote_paths(manifest: &Manifest) -> Result<()> {
    let mods = manifest.mods.iter().flat_map(|entry| {
        entry
            .files
            .iter()
            .map(|file| (entry.id.as_str(), file.path.as_str()))
    });
    let apps = manifest.apps.iter().flat_map(|entry| {
        entry
            .files
            .iter()
            .map(|file| (entry.id.as_str(), file.file.path.as_str()))
    });
    validate_destinations(
        mods.chain(apps)
            .chain([("manifest", brahmin_core::manifest::MANIFEST_FILENAME)]),
    )
    .context("checking shared Proton Drive paths")
}
