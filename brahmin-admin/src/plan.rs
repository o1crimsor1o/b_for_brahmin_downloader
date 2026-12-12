//! Public manifest generation and local checks.
//!
//! Everything here works from local files and an already downloaded manifest, so it never touches
//! the network. [`crate::publish`] uses it to work out what a publish must write.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    path::Path,
};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    catalog::AdminCatalog,
    integrity::hash_reader,
    manifest::{
        App, AppFile, Manifest, ManifestFile, Mod, Preset, UpdatePolicy, is_relative_path,
        validate_destinations,
    },
    parallel,
};

use crate::extra;

/// Prints what publishing would change compared with `previous`.
///
/// # Errors
///
/// Fails when a local file is missing or changed, or the resulting manifest is invalid.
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
///
/// Both keys together are unique because validation rejects repeated filenames.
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

/// Published app files keyed by app ID and filename.
///
/// Both keys together identify one build.
pub fn published_app_files(manifest: &Manifest) -> BTreeMap<(&str, &str), &ManifestFile> {
    manifest
        .apps
        .iter()
        .flat_map(|entry| {
            entry
                .files
                .iter()
                .map(move |file| ((entry.id.as_str(), file.file.filename.as_str()), &file.file))
        })
        .collect()
}

/// Returns the share path for a new or changed mod file.
///
/// The path is named by the file's SHA-256, so an upload never overwrites a file that the live
/// catalog references.
pub fn remote_path(sha256: &str, filename: &str) -> String {
    format!("mods/{}/{filename}", sha256.to_ascii_lowercase())
}

/// Like [`remote_path`], for app builds.
pub fn app_remote_path(sha256: &str, filename: &str) -> String {
    format!("apps/{}/{filename}", sha256.to_ascii_lowercase())
}

/// Builds the published `apps` from the catalog's shared apps. A catalog without apps keeps the previously
/// published ones, so publishing mods never drops apps an earlier publisher version published.
///
/// # Errors
///
/// Fails when a shared app has no version or no build.
fn prepare_apps(catalog: &AdminCatalog, previous: Option<&Manifest>) -> Result<Vec<App>> {
    if catalog.apps.is_empty() {
        return Ok(previous
            .map(|previous| previous.apps.clone())
            .unwrap_or_default());
    }
    let published = previous.map(published_app_files).unwrap_or_default();
    let mut apps = Vec::new();
    for (id, app) in catalog.apps.iter().filter(|(_, app)| app.shared) {
        ensure!(
            !app.version.trim().is_empty(),
            "shared app {id:?} needs a version"
        );
        ensure!(!app.files.is_empty(), "shared app {id:?} has no files");
        let files = app
            .files
            .iter()
            .map(|file| {
                let path = published
                    .get(&(id.as_str(), file.filename.as_str()))
                    .filter(|old| {
                        old.size_bytes == file.size_bytes
                            && old.sha256.eq_ignore_ascii_case(&file.sha256)
                    })
                    .map_or_else(
                        || app_remote_path(&file.sha256, &file.filename),
                        |old| old.path.clone(),
                    );
                AppFile {
                    platform: file.platform,
                    file: ManifestFile {
                        filename: file.filename.clone(),
                        path,
                        sha256: file.sha256.clone(),
                        size_bytes: file.size_bytes,
                        update_policy: UpdatePolicy::Overwrite,
                    },
                }
            })
            .collect();
        apps.push(App {
            id: id.clone(),
            name: app.name.clone(),
            version: app.version.clone(),
            url: app.url.clone(),
            files,
        });
    }
    Ok(apps)
}

/// The local build behind a published app file.
///
/// # Errors
///
/// Fails when the catalog has no such build.
pub fn app_source<'a>(catalog: &'a AdminCatalog, id: &str, filename: &str) -> Result<&'a Path> {
    catalog
        .apps
        .get(id)
        .and_then(|app| app.files.iter().find(|file| file.filename == filename))
        .map(|file| file.source.as_path())
        .with_context(|| format!("Missing local build for app {id:?}/{filename}"))
}

/// Returns the library path behind a published mod file.
///
/// # Errors
///
/// Fails when the catalog has no such file or its source path is unsafe.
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

/// Checks that every local source still has the contents the manifest promises. `root` must be
/// canonical.
///
/// # Errors
///
/// Fails when a source is missing, changed, not a regular file, or reached through a link that
/// leaves the library.
pub fn validate_sources(catalog: &AdminCatalog, manifest: &Manifest, root: &Path) -> Result<()> {
    ensure!(root.is_dir(), "local mods root must be a directory");
    let mods: Vec<_> = manifest
        .mods
        .iter()
        .flat_map(|entry| entry.files.iter().map(|file| (entry.id.as_str(), file)))
        .collect();
    parallel::try_map(&mods, |(id, file)| {
        let path = root.join(source_path(catalog, id, &file.filename)?);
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
        let (sha256, size) = hash_reader(source).with_context(|| format!("hashing {path:?}"))?;
        ensure!(
            sha256.eq_ignore_ascii_case(&file.sha256) && size == file.size_bytes,
            "source {path:?} changed since import; re-import the catalog before planning"
        );
        Ok(())
    })?;
    let apps: Vec<_> = manifest
        .apps
        .iter()
        .flat_map(|app| app.files.iter().map(|file| (app.id.as_str(), &file.file)))
        .collect();
    parallel::try_map(&apps, |(id, file)| {
        let path = app_source(catalog, id, &file.filename)?;
        ensure!(
            path.canonicalize()
                .with_context(|| format!("resolving app build {path:?}"))?
                == path,
            "app build {path:?} moved or is now reached through a symbolic link; set the app again"
        );
        ensure!(
            path.metadata()?.is_file(),
            "app build {path:?} must be a regular file"
        );
        let (sha256, size) =
            hash_reader(File::open(path).with_context(|| format!("opening app build {path:?}"))?)
                .with_context(|| format!("hashing app build {path:?}"))?;
        ensure!(
            sha256.eq_ignore_ascii_case(&file.sha256) && size == file.size_bytes,
            "app build {path:?} changed since it was set; set the app again to publish the new build"
        );
        Ok(())
    })?;
    Ok(())
}

/// Lists the mods that would be published without anyone having said whether they are adult content,
/// as preview lines. The public catalog has no such state and calls them safe. Returns nothing when
/// every mod is marked.
pub fn unmarked_nsfw(catalog: &AdminCatalog) -> Vec<String> {
    let names: Vec<_> = catalog
        .mods
        .values()
        .filter(|entry| {
            entry.shared && entry.nsfw.is_none() && entry.files.values().any(|file| file.upload)
        })
        .map(|entry| format!("  {}", entry.name))
        .collect();
    if names.is_empty() {
        return names;
    }
    let mut lines = vec![format!(
        "NSFW is not set for {} shared mods. They are published as not NSFW. Export the profile again from Manager 0.40.3 or later, or use Edit mod.",
        names.len()
    )];
    lines.extend(names);
    lines
}

/// Builds the public manifest from the catalog selection. Files whose content
/// is unchanged since `previous` keep their published path.
///
/// `last_updated` is left empty for the caller to set.
///
/// # Errors
///
/// Fails when the catalog, `previous`, or the result is invalid, or a shared mod or app has no
/// version.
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
        apps: prepare_apps(catalog, previous)?,
        presets,
        mods,
    };
    candidate.validate()?;
    validate_remote_paths(&candidate)?;
    Ok(candidate)
}

/// Builds the public presets from the catalog's mod lists.
///
/// The `all` preset always comes first and lists everything, unless a mod list with that ID defines
/// it. Only mods in `public_ids` are included, so private mods are never named.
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

/// Keeps earlier presets that have no explicit members and are missing from `presets`. They were
/// published before presets listed their mods and still work through mod tags.
pub fn retain_legacy_presets(presets: &mut Vec<Preset>, previous: &[Preset]) {
    for preset in previous {
        if preset.mod_ids.is_none() && !presets.iter().any(|entry| entry.id == preset.id) {
            presets.push(preset.clone());
        }
    }
}

/// Checks that all files in the share can have their own path.
///
/// # Errors
///
/// Fails when a path is unsafe, repeated, inside another file's path, or the same as the
/// manifest's.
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
