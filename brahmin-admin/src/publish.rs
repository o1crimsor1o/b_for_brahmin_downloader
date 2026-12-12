//! Shared catalog publishing and rollback.
//!
//! A publish has two halves. The `plan_*` functions read the share and produce a [`PublishPlan`]
//! without writing anything. [`execute`] then carries out exactly that plan, and refuses if the
//! share changed in between.
//!
//! The manifest is uploaded last, after every file it names has been read back through the Viewer
//! link. A failure before that leaves the old catalog working.

use std::{
    collections::{BTreeSet, HashMap},
    fs::File,
    io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    backend::{ConflictStrategy, ProtonBackend},
    catalog::AdminCatalog,
    integrity::HashingWriter,
    manifest::{MANIFEST_FILENAME, Manifest, ManifestFile, Preset, validate_destinations},
    share_settings::ShareAccess,
    size::format_bytes,
};

use crate::{drive::CliBackend, drive_path, extra, history, plan, snapshot::VerifiedSnapshot};

/// Every public write a publish will make, computed without writing anything.
pub struct PublishPlan {
    /// The catalog the plan was made from, so the GUI can save it after publishing.
    #[cfg(feature = "gui")]
    catalog: AdminCatalog,
    /// Authenticated path of the public folder.
    destination: String,
    /// Viewer link the plan was made with.
    share_url: String,
    /// The share listing the plan was built against. Preset-only plans skip the
    /// full share walk and rely on the manifest hash instead.
    remote_paths: Option<BTreeSet<String>>,
    /// The live catalog, or `None` for a new share.
    baseline: Option<Baseline>,
    /// The manifest to publish.
    manifest: Manifest,
    /// Files already on Drive that no live catalog vouches for, so they must be hashed.
    verify: Vec<ManifestFile>,
    /// Files to upload.
    uploads: Vec<PlannedUpload>,
    /// Standalone files to upload, or to check when already there.
    extras: Vec<extra::Upload>,
    /// The preview, one line per entry.
    pub lines: Vec<String>,
}

/// The live public catalog the plan replaces. It is saved privately before
/// publishing so it can be restored.
struct Baseline {
    /// The parsed catalog.
    manifest: Manifest,
    /// SHA-256 of the exact bytes, to detect another publisher.
    hash: String,
    /// The bytes as downloaded.
    bytes: Vec<u8>,
}

/// A catalog file to upload.
struct PlannedUpload {
    /// Canonical local path.
    source: PathBuf,
    /// Public entry, with the path to upload to.
    file: ManifestFile,
}

#[cfg(feature = "gui")]
impl PublishPlan {
    /// Returns the catalog the plan was made from.
    pub fn catalog(&self) -> &AdminCatalog {
        &self.catalog
    }
}

/// Plans a publish for the GUI or CLI. With `include_files` false, only presets change.
///
/// # Errors
///
/// Fails when the destination cannot be verified, or for the same reasons as [`plan_files`] and
/// [`plan_presets`].
pub async fn preview(
    catalog: AdminCatalog,
    mods_root: &Path,
    shared_root: &str,
    access: &ShareAccess,
    include_files: bool,
) -> Result<PublishPlan> {
    let (backend, _) = verified_destination(shared_root, access).await?;
    if include_files {
        plan_files(
            &backend,
            catalog,
            mods_root,
            shared_root,
            &access.link,
            &crate::selection::timestamp()?,
            true,
        )
        .await
    } else {
        plan_presets(&backend, catalog, shared_root, &access.link).await
    }
}

/// Plans republishing a saved catalog. Every file it references must still be on Drive.
///
/// # Errors
///
/// Fails when the saved catalog or destination cannot be verified, a file it needs is missing, or
/// the share has no live catalog.
pub async fn preview_rollback(
    catalog: AdminCatalog,
    shared_root: &str,
    access: &ShareAccess,
    saved_name: &str,
) -> Result<PublishPlan> {
    let saved = history::load(&history::private_dir(), saved_name).await?;
    let (backend, _) = verified_destination(shared_root, access).await?;
    plan_rollback(
        &backend,
        catalog,
        shared_root,
        &access.link,
        saved_name,
        saved,
        &crate::selection::timestamp()?,
    )
    .await
}

/// Carries out a plan. The live catalog is saved to the private archive first.
///
/// # Errors
///
/// Fails when the Viewer link or share changed since the preview, the live catalog cannot be saved,
/// or an upload or its verification fails.
pub async fn execute(plan: &PublishPlan, access: &ShareAccess) -> Result<()> {
    ensure!(
        access.link == plan.share_url,
        "The Viewer link changed after the preview. Preview again before publishing."
    );
    let (backend, verified_root) = verified_destination(&plan.destination, access).await?;
    if let Some(baseline) = &plan.baseline {
        history::save(
            &history::private_dir(),
            &plan.destination,
            &baseline.manifest.last_updated,
            &baseline.bytes,
        )
        .await
        .context("Saving the current public catalog to the private archive before publishing. Create the folder or set BRAHMIN_PRIVATE_DIR")?;
    }
    apply(&backend, plan, &verified_root).await
}

/// Publishes to a fresh share from the CLI. With `dry_run`, only prints the plan.
///
/// # Errors
///
/// Fails when the share already has a catalog or unrelated files, or for the same reasons as
/// [`execute`].
pub async fn initial(
    catalog: AdminCatalog,
    mods_root: &Path,
    shared_root: &str,
    last_updated: &str,
    dry_run: bool,
) -> Result<()> {
    let access = cli_share_access()?;
    let (backend, _) = verified_destination(shared_root, &access).await?;
    let plan = plan_files(
        &backend,
        catalog,
        mods_root,
        shared_root,
        &access.link,
        last_updated,
        false,
    )
    .await?;
    run_cli(&plan, &access, dry_run).await
}

/// Publishes the catalog's selection from the CLI. With `dry_run`, only prints the plan.
///
/// # Errors
///
/// Fails when planning or publishing fails.
pub async fn selected(
    catalog: AdminCatalog,
    mods_root: &Path,
    shared_root: &str,
    dry_run: bool,
) -> Result<()> {
    let access = cli_share_access()?;
    let plan = preview(catalog, mods_root, shared_root, &access, true).await?;
    run_cli(&plan, &access, dry_run).await
}

/// Republishes a saved catalog from the CLI. With `dry_run`, only prints the plan.
///
/// # Errors
///
/// Fails when planning or publishing fails.
pub async fn rollback(
    catalog: AdminCatalog,
    shared_root: &str,
    saved_name: &str,
    dry_run: bool,
) -> Result<()> {
    let access = cli_share_access()?;
    let plan = preview_rollback(catalog, shared_root, &access, saved_name).await?;
    run_cli(&plan, &access, dry_run).await
}

/// Prints a plan and carries it out unless `dry_run` is set.
///
/// # Errors
///
/// Returns any error from [`execute`].
async fn run_cli(plan: &PublishPlan, access: &ShareAccess, dry_run: bool) -> Result<()> {
    for line in &plan.lines {
        println!("{line}");
    }
    if dry_run {
        println!("Dry run complete. Nothing was written.");
        return Ok(());
    }
    execute(plan, access).await?;
    println!("Upload verified and public JSON published.");
    Ok(())
}

/// Checks that the folder and Viewer link match. Returns a backend limited to that folder and its
/// pinned path.
///
/// # Errors
///
/// Fails when the path is invalid or the two do not refer to the same folder.
async fn verified_destination(
    shared_root: &str,
    access: &ShareAccess,
) -> Result<(CliBackend, String)> {
    drive_path(shared_root)?;
    let mut backend = CliBackend::new(access.password());
    let verified_root = backend
        .verify_publish_destination(shared_root, &access.link)
        .await
        .context("Checking the publish destination. Sign in with proton-drive auth login and confirm the folder and Viewer link refer to the same Proton Drive folder")?;
    Ok((backend, verified_root))
}

/// Plans a manifest update that changes only presets.
///
/// # Errors
///
/// Fails when a mod list is invalid or the share has no valid live catalog.
async fn plan_presets(
    backend: &impl ProtonBackend,
    catalog: AdminCatalog,
    destination: &str,
    link: &str,
) -> Result<PublishPlan> {
    catalog.validate_mod_lists()?;
    let baseline = read_baseline(backend, link)
        .await
        .context("Preset-only publishing needs an existing public catalog. To publish a new catalog, include selected files.")?;
    let mut manifest = baseline.manifest.clone();
    let public_ids = manifest
        .mods
        .iter()
        .filter(|entry| {
            catalog
                .mods
                .get(&entry.id)
                .is_some_and(|local| local.shared && local.files.values().any(|file| file.upload))
        })
        .map(|entry| entry.id.as_str());
    let mut presets = plan::catalog_presets(&catalog, public_ids);
    plan::retain_legacy_presets(&mut presets, &manifest.presets);
    manifest.presets = presets;
    manifest.last_updated = crate::selection::timestamp()?;
    manifest.validate()?;
    let lines = summarize(
        destination,
        Some(&baseline.manifest),
        &manifest,
        &[],
        &[],
        &[],
    );
    Ok(PublishPlan {
        #[cfg(feature = "gui")]
        catalog,
        destination: destination.to_owned(),
        share_url: link.to_owned(),
        remote_paths: None,
        baseline: Some(baseline),
        manifest,
        verify: Vec::new(),
        uploads: Vec::new(),
        extras: Vec::new(),
        lines,
    })
}

/// Plans a publish of the catalog's mods, apps, and standalone files.
///
/// With `append` false the share must be fresh: it may hold only files from an earlier attempt at
/// the same publish.
///
/// # Errors
///
/// Fails when nothing is selected, a local file is missing or changed, the manifest is invalid, or
/// a path collides with other files in the share.
async fn plan_files(
    backend: &impl ProtonBackend,
    catalog: AdminCatalog,
    mods_root: &Path,
    destination: &str,
    share_url: &str,
    last_updated: &str,
    append: bool,
) -> Result<PublishPlan> {
    ensure!(
        !last_updated.trim().is_empty(),
        "provide a manifest timestamp"
    );
    let root = mods_root
        .canonicalize()
        .context("opening local mods root")?;
    let remote_paths: BTreeSet<String> = backend
        .list_shared_folder(share_url)
        .await?
        .into_iter()
        .map(|entry| entry.path)
        .collect();
    let baseline = if append && remote_paths.contains(MANIFEST_FILENAME) {
        Some(read_baseline(backend, share_url).await?)
    } else {
        None
    };
    let previous = baseline.as_ref().map(|baseline| &baseline.manifest);
    let mut manifest = plan::prepare(&catalog, previous)?;
    let extras = extra::prepare(&catalog, mods_root)?;
    ensure!(
        !manifest.mods.is_empty() || !manifest.apps.is_empty() || !extras.is_empty(),
        "catalog contains no selected shared files"
    );
    manifest.last_updated = last_updated.to_owned();
    plan::validate_sources(&catalog, &manifest, &root)?;

    let expected: BTreeSet<_> = manifest
        .mods
        .iter()
        .flat_map(|entry| entry.files.iter().map(|file| file.path.as_str()))
        .chain(app_files(&manifest).map(|(_, file)| file.path.as_str()))
        .chain(extras.iter().map(|file| file.remote_path.as_str()))
        .collect();
    if previous.is_some() {
        validate_destinations(
            remote_paths
                .iter()
                .map(String::as_str)
                .filter(|path| !expected.contains(path))
                .map(|path| ("current share", path))
                .chain(expected.iter().map(|path| ("selected files", *path))),
        )?;
    } else {
        for path in &remote_paths {
            ensure!(
                expected.contains(path.as_str()),
                "publishing without an existing manifest requires a fresh share; found {path:?}"
            );
        }
    }

    let published: BTreeSet<&str> = previous
        .iter()
        .flat_map(|previous| {
            previous
                .mods
                .iter()
                .flat_map(|entry| entry.files.iter())
                .chain(app_files(previous).map(|(_, file)| file))
        })
        .map(|file| file.path.as_str())
        .collect();
    let mut verify = Vec::new();
    let mut uploads = Vec::new();
    for entry in &manifest.mods {
        for file in &entry.files {
            if published.contains(file.path.as_str()) {
                continue;
            }
            if remote_paths.contains(&file.path) {
                verify.push(file.clone());
            } else {
                uploads.push(PlannedUpload {
                    source: root.join(plan::source_path(&catalog, &entry.id, &file.filename)?),
                    file: file.clone(),
                });
            }
        }
    }
    for (id, file) in app_files(&manifest) {
        if published.contains(file.path.as_str()) {
            continue;
        }
        if remote_paths.contains(&file.path) {
            verify.push(file.clone());
        } else {
            uploads.push(PlannedUpload {
                source: plan::app_source(&catalog, id, &file.filename)?.to_owned(),
                file: file.clone(),
            });
        }
    }
    let lines = summarize(destination, previous, &manifest, &uploads, &verify, &extras);
    Ok(PublishPlan {
        #[cfg(feature = "gui")]
        catalog,
        destination: destination.to_owned(),
        share_url: share_url.to_owned(),
        remote_paths: Some(remote_paths),
        baseline,
        manifest,
        verify,
        uploads,
        extras,
        lines,
    })
}

/// Every published app file with its app ID.
///
/// Pairs every published app file with its app ID.
fn app_files(manifest: &Manifest) -> impl Iterator<Item = (&str, &ManifestFile)> {
    manifest.apps.iter().flat_map(|app| {
        app.files
            .iter()
            .map(move |file| (app.id.as_str(), &file.file))
    })
}

/// Plans republishing `saved` with a new timestamp.
///
/// # Errors
///
/// Fails when a file it needs is no longer in the share or there is no live catalog to replace.
async fn plan_rollback(
    backend: &impl ProtonBackend,
    #[cfg_attr(not(feature = "gui"), allow(unused_variables))] catalog: AdminCatalog,
    destination: &str,
    share_url: &str,
    saved_name: &str,
    mut saved: Manifest,
    last_updated: &str,
) -> Result<PublishPlan> {
    let remote_paths: BTreeSet<String> = backend
        .list_shared_folder(share_url)
        .await?
        .into_iter()
        .map(|entry| entry.path)
        .collect();
    let missing: Vec<_> = saved
        .mods
        .iter()
        .flat_map(|entry| entry.files.iter().map(|file| file.path.as_str()))
        .chain(
            saved
                .apps
                .iter()
                .flat_map(|app| app.files.iter().map(|file| file.file.path.as_str())),
        )
        .filter(|path| !remote_paths.contains(*path))
        .collect();
    ensure!(
        missing.is_empty(),
        "The saved catalog references files that are no longer on Drive, for example {:?}. Restore them from Proton Drive Trash first.",
        missing.iter().take(3).collect::<Vec<_>>()
    );
    let baseline = read_baseline(backend, share_url)
        .await
        .context("Rolling back needs an existing public catalog")?;
    let saved_on = saved.last_updated.clone();
    saved.last_updated = last_updated.to_owned();
    saved.validate()?;
    let mut lines = vec![format!(
        "Roll back to the catalog published {saved_on} ({saved_name})"
    )];
    lines.extend(summarize(
        destination,
        Some(&baseline.manifest),
        &saved,
        &[],
        &[],
        &[],
    ));
    Ok(PublishPlan {
        #[cfg(feature = "gui")]
        catalog,
        destination: destination.to_owned(),
        share_url: share_url.to_owned(),
        remote_paths: Some(remote_paths),
        baseline: Some(baseline),
        manifest: saved,
        verify: Vec::new(),
        uploads: Vec::new(),
        extras: Vec::new(),
        lines,
    })
}

/// Uploads and verifies a plan's files, then replaces the manifest. `shared_root` is the pinned
/// folder path.
///
/// # Errors
///
/// Fails when the share changed since the preview, a local source changed or is a symbolic link, or
/// an upload or its verification fails.
async fn apply(backend: &impl ProtonBackend, plan: &PublishPlan, shared_root: &str) -> Result<()> {
    let share_url = plan.share_url.as_str();
    if let Some(planned) = &plan.remote_paths {
        let current: BTreeSet<String> = backend
            .list_shared_folder(share_url)
            .await?
            .into_iter()
            .map(|entry| entry.path)
            .collect();
        ensure!(
            &current == planned,
            "The public folder changed after the preview. Preview again before publishing."
        );
    }
    for file in &plan.verify {
        verify_remote(backend, share_url, &file.path, &file.sha256).await?;
    }
    for upload in &plan.uploads {
        let file = &upload.file;
        let (parent, _) = file
            .path
            .rsplit_once('/')
            .context("expected a mod subfolder")?;
        let canonical_source = upload.source.canonicalize()?;
        ensure!(
            canonical_source == upload.source,
            "source {:?} traverses a symbolic link",
            upload.source
        );
        let name = Path::new(&file.filename)
            .file_name()
            .context("expected an upload filename")?;
        let snapshot =
            VerifiedSnapshot::create_named(&canonical_source, name, &file.sha256, file.size_bytes)?;
        backend
            .upload_file(
                &snapshot.path,
                &format!("{shared_root}/{parent}"),
                ConflictStrategy::Replace,
            )
            .await
            .with_context(|| format!("uploading {:?}", file.path))?;
        verify_remote(backend, share_url, &file.path, &file.sha256).await?;
    }
    let existing: BTreeSet<&str> = plan
        .remote_paths
        .iter()
        .flatten()
        .map(String::as_str)
        .collect();
    upload_extras(
        backend,
        share_url,
        shared_root,
        &plan.extras,
        &existing,
        false,
    )
    .await?;
    write_public_manifest(
        backend,
        shared_root,
        share_url,
        &plan.manifest,
        plan.baseline
            .as_ref()
            .map(|baseline| baseline.hash.as_str()),
    )
    .await
}

/// Describes a plan's changes for the preview.
fn summarize(
    destination: &str,
    previous: Option<&Manifest>,
    manifest: &Manifest,
    uploads: &[PlannedUpload],
    verify: &[ManifestFile],
    extras: &[extra::Upload],
) -> Vec<String> {
    let mut lines = vec![
        format!("Public Drive folder {destination}"),
        "Nothing has been written yet.".to_owned(),
        match previous {
            Some(previous) => format!(
                "Catalog timestamp {} → {}",
                previous.last_updated, manifest.last_updated
            ),
            None => format!("New public catalog · timestamp {}", manifest.last_updated),
        },
        String::new(),
    ];

    let before: HashMap<_, _> = previous
        .iter()
        .flat_map(|previous| &previous.mods)
        .map(|entry| (entry.id.as_str(), entry))
        .collect();
    let mut mod_lines = Vec::new();
    let mut unchanged = 0;
    for entry in &manifest.mods {
        match before.get(entry.id.as_str()) {
            None => mod_lines.push(format!(
                "  New {} {} · {} files",
                entry.name,
                entry.version,
                entry.files.len()
            )),
            Some(old) if *old == entry => unchanged += 1,
            Some(old) => mod_lines.push(format!(
                "  Update {} {} → {} · {} → {} files",
                entry.name,
                old.version,
                entry.version,
                old.files.len(),
                entry.files.len()
            )),
        }
    }
    for old in before.values() {
        if !manifest.mods.iter().any(|entry| entry.id == old.id) {
            mod_lines.push(format!("  Remove {} {}", old.name, old.version));
        }
    }
    lines.push(format!(
        "Mods · {} changed · {unchanged} unchanged",
        mod_lines.len()
    ));
    mod_lines.sort();
    lines.append(&mut mod_lines);

    let apps_before: HashMap<_, _> = previous
        .iter()
        .flat_map(|previous| &previous.apps)
        .map(|app| (app.id.as_str(), app))
        .collect();
    let mut app_lines = Vec::new();
    for app in &manifest.apps {
        match apps_before.get(app.id.as_str()) {
            None => app_lines.push(format!(
                "  New app {} {} · {} files",
                app.name,
                app.version,
                app.files.len()
            )),
            Some(old) if *old == app => {}
            Some(old) => app_lines.push(format!(
                "  Update app {} {} → {}",
                app.name, old.version, app.version
            )),
        }
    }
    for old in apps_before.values() {
        if !manifest.apps.iter().any(|app| app.id == old.id) {
            app_lines.push(format!("  Remove app {} {}", old.name, old.version));
        }
    }
    if !app_lines.is_empty() {
        lines.push(format!("Apps · {} changed", app_lines.len()));
        app_lines.sort();
        lines.append(&mut app_lines);
    }

    let published = previous.map(plan::published_files).unwrap_or_default();
    let published_apps = previous.map(plan::published_app_files).unwrap_or_default();
    let upload_bytes = uploads.iter().fold(0_u64, |total, upload| {
        total.saturating_add(upload.file.size_bytes)
    });
    lines.push(format!(
        "Files · upload {} ({}) · verify {} already on Drive",
        uploads.len(),
        format_bytes(upload_bytes),
        verify.len()
    ));
    let replaced: BTreeSet<&str> = manifest
        .mods
        .iter()
        .flat_map(|entry| {
            entry.files.iter().filter_map(|file| {
                published
                    .get(&(entry.id.as_str(), file.filename.as_str()))
                    .filter(|old| old.path != file.path)
                    .map(|_| file.path.as_str())
            })
        })
        .chain(app_files(manifest).filter_map(|(id, file)| {
            published_apps
                .get(&(id, file.filename.as_str()))
                .filter(|old| old.path != file.path)
                .map(|_| file.path.as_str())
        }))
        .collect();
    lines.extend(uploads.iter().map(|upload| {
        let action = if replaced.contains(upload.file.path.as_str()) {
            "Replace"
        } else {
            "Upload"
        };
        format!(
            "  {action} {} · {}",
            upload.file.path,
            format_bytes(upload.file.size_bytes)
        )
    }));
    let kept: BTreeSet<&str> = manifest
        .mods
        .iter()
        .flat_map(|entry| entry.files.iter().map(|file| file.path.as_str()))
        .chain(app_files(manifest).map(|(_, file)| file.path.as_str()))
        .collect();
    let retired: BTreeSet<&str> = published
        .values()
        .chain(published_apps.values())
        .map(|file| file.path.as_str())
        .filter(|path| !kept.contains(path))
        .collect();
    if !retired.is_empty() {
        lines.push(format!(
            "No longer in the catalog · {} files stay on Drive until you move them to Trash",
            retired.len()
        ));
        lines.extend(retired.iter().map(|path| format!("  {path}")));
    }
    if !extras.is_empty() {
        lines.push(format!("Extra files · verify or upload {}", extras.len()));
        lines.extend(
            extras
                .iter()
                .map(|file| format!("  {} · {}", file.remote_path, format_bytes(file.size_bytes))),
        );
    }

    let old_presets: &[Preset] = previous.map_or(&[], |previous| &previous.presets);
    let mut preset_lines = Vec::new();
    for preset in &manifest.presets {
        match old_presets.iter().find(|old| old.id == preset.id) {
            None => preset_lines.push(format!(
                "  New preset {}{}",
                preset.label,
                member_count(preset)
            )),
            Some(old) if old == preset => {}
            Some(old) => {
                if old.label != preset.label {
                    preset_lines.push(format!("  Rename {} → {}", old.label, preset.label));
                }
                if old.mod_ids != preset.mod_ids {
                    preset_lines.push(format!(
                        "  Change {} membership{} →{}",
                        preset.label,
                        member_count(old),
                        member_count(preset)
                    ));
                }
            }
        }
    }
    for old in old_presets {
        if !manifest.presets.iter().any(|preset| preset.id == old.id) {
            preset_lines.push(format!("  Remove preset {}", old.label));
        }
    }
    lines.push(format!("Presets · {} changes", preset_lines.len()));
    lines.append(&mut preset_lines);
    lines
}

/// Describes a preset's size for the preview.
fn member_count(preset: &Preset) -> String {
    preset.mod_ids.as_ref().map_or_else(
        || " (tag filter)".to_owned(),
        |ids| format!(" ({} mods)", ids.len()),
    )
}

/// Replaces the public manifest and reads it back.
///
/// Pass the live manifest's hash as `expected_hash` to detect another publisher. Proton Drive has
/// no conditional upload, so a small window between that check and the upload remains.
///
/// # Errors
///
/// Fails when the live manifest changed, or the upload or its verification fails.
async fn write_public_manifest(
    backend: &impl ProtonBackend,
    shared_root: &str,
    share_url: &str,
    manifest: &Manifest,
    expected_hash: Option<&str>,
) -> Result<()> {
    if let Some(expected_hash) = expected_hash {
        verify_remote(backend, share_url, MANIFEST_FILENAME, expected_hash)
            .await
            .context("the published manifest changed during the upload")?;
    }
    let staging = tempfile::tempdir().context("creating manifest staging directory")?;
    let manifest_path = staging.path().join(MANIFEST_FILENAME);
    let output = File::create(&manifest_path)?;
    serde_json::to_writer_pretty(output, manifest)?;
    backend
        .upload_file(&manifest_path, shared_root, ConflictStrategy::Replace)
        .await
        .context("publishing the public manifest")?;
    let (sha256, _) = brahmin_core::integrity::hash_reader(File::open(&manifest_path)?)?;
    verify_remote(backend, share_url, MANIFEST_FILENAME, &sha256).await?;
    Ok(())
}

/// Downloads the live manifest and returns it with its SHA-256.
///
/// # Errors
///
/// Fails for the same reasons as [`read_baseline`].
#[cfg(feature = "gui")]
pub(crate) async fn read_public_manifest(
    backend: &impl ProtonBackend,
    url: &str,
) -> Result<(Manifest, String)> {
    let baseline = read_baseline(backend, url).await?;
    Ok((baseline.manifest, baseline.hash))
}

/// Downloads and checks the live manifest.
///
/// # Errors
///
/// Fails when it is missing, larger than 16 MiB, or invalid.
async fn read_baseline(backend: &impl ProtonBackend, url: &str) -> Result<Baseline> {
    let mut bytes = Vec::new();
    let mut remaining: usize = 16 * 1024 * 1024;
    let mut limit = |size: usize| {
        remaining = remaining
            .checked_sub(size)
            .ok_or_else(|| io::Error::other("public manifest exceeds 16 MiB"))?;
        Ok(())
    };
    backend
        .download_file_stream(url, MANIFEST_FILENAME, &mut bytes, Some(&mut limit))
        .await?;
    let (hash, _) = brahmin_core::integrity::hash_reader(bytes.as_slice())?;
    let manifest: Manifest =
        serde_json::from_slice(&bytes).context("reading the published manifest")?;
    manifest.validate()?;
    plan::validate_remote_paths(&manifest)?;
    Ok(Baseline {
        manifest,
        hash,
        bytes,
    })
}

/// Publishes only the standalone files, without changing the manifest.
///
/// # Errors
///
/// Fails when nothing is selected, a file changed since it was selected, the destination cannot be
/// verified, or an upload fails.
pub async fn extras(catalog: &AdminCatalog, mods_root: &Path, shared_root: &str) -> Result<()> {
    drive_path(shared_root)?;
    let files = extra::prepare(catalog, mods_root)?;
    ensure!(
        !files.is_empty(),
        "catalog contains no selected extra files"
    );
    let access = cli_share_access()?;
    let share_url = &access.link;
    let mut backend = CliBackend::new(access.password());
    let verified_root = backend
        .verify_publish_destination(shared_root, share_url)
        .await
        .context("Checking the authenticated publish destination")?;
    let listing = backend.list_shared_folder(share_url).await?;
    let existing: BTreeSet<_> = listing.iter().map(|entry| entry.path.as_str()).collect();
    let candidate_paths: BTreeSet<_> = files.iter().map(|file| file.remote_path.as_str()).collect();
    brahmin_core::manifest::validate_destinations(
        existing
            .iter()
            .copied()
            .filter(|path| {
                path.to_ascii_lowercase().starts_with("extra/")
                    || path.eq_ignore_ascii_case("extra")
            })
            .filter(|path| !candidate_paths.contains(path))
            .map(|path| ("current share", path))
            .chain(candidate_paths.iter().map(|path| ("extra files", *path))),
    )?;
    upload_extras(&backend, share_url, &verified_root, &files, &existing, true).await?;
    println!("Verified {} extra files", files.len());
    Ok(())
}

/// Uploads standalone files and verifies them, skipping those already in the share.
///
/// `existing` lists the share's paths. With `allow_replace` false, a different file at the same
/// path is an error.
///
/// # Errors
///
/// Fails when a source changed, a different file is in the way, or an upload or its verification
/// fails.
async fn upload_extras(
    backend: &impl ProtonBackend,
    share_url: &str,
    shared_root: &str,
    files: &[extra::Upload],
    existing: &BTreeSet<&str>,
    allow_replace: bool,
) -> Result<()> {
    for file in files {
        if existing.contains(file.remote_path.as_str()) {
            let actual = remote_hash(backend, share_url, &file.remote_path).await?;
            if actual.eq_ignore_ascii_case(&file.sha256) {
                continue;
            }
            ensure!(
                allow_replace,
                "remote hash mismatch for {:?}",
                file.remote_path
            );
        }
        let (parent, _) = file
            .remote_path
            .rsplit_once('/')
            .context("expected an extra subfolder")?;
        let snapshot = VerifiedSnapshot::create(&file.source, &file.sha256, file.size_bytes)?;
        backend
            .upload_file(
                &snapshot.path,
                &format!("{shared_root}/{parent}"),
                ConflictStrategy::Replace,
            )
            .await
            .with_context(|| format!("uploading {:?}", file.remote_path))?;
        verify_remote(backend, share_url, &file.remote_path, &file.sha256).await?;
    }
    Ok(())
}

/// Checks a file in the share against a hash.
///
/// # Errors
///
/// Fails when it cannot be downloaded or differs.
async fn verify_remote(
    backend: &impl ProtonBackend,
    share_url: &str,
    path: &str,
    sha256: &str,
) -> Result<()> {
    ensure!(
        remote_hash(backend, share_url, path)
            .await?
            .eq_ignore_ascii_case(sha256),
        "remote hash mismatch for {path:?}"
    );
    Ok(())
}

/// Downloads a file through the Viewer link and returns its SHA-256.
///
/// # Errors
///
/// Fails when it cannot be downloaded.
async fn remote_hash(backend: &impl ProtonBackend, share_url: &str, path: &str) -> Result<String> {
    let mut writer = HashingWriter::new(io::sink());
    backend
        .download_file_stream(share_url, path, &mut writer, None)
        .await
        .with_context(|| format!("verifying {path:?} through the Viewer link"))?;
    Ok(writer.finish())
}

/// Reads the Viewer link and password for CLI publishing.
///
/// # Errors
///
/// Fails when `BRAHMIN_SHARE_URL` is missing or malformed.
pub fn cli_share_access() -> Result<ShareAccess> {
    let access = ShareAccess::from_env();
    access.validate("Set BRAHMIN_SHARE_URL in the shell, or use Settings in the GUI.")?;
    Ok(access)
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, collections::BTreeMap, io::Write};

    use brahmin_core::{
        backend::{RateLimiter, RemoteEntry},
        catalog::{CatalogFile, CatalogMod, ModList},
        integrity::hash_reader,
        manifest::{Manifest, UpdatePolicy},
    };

    use super::*;

    /// An in-memory share rooted at `/my-files/Test`.
    #[derive(Default)]
    struct FakeDrive {
        /// Contents by share path.
        files: RefCell<BTreeMap<String, Vec<u8>>>,
        /// Path whose upload fails, if any.
        fail_upload: RefCell<Option<String>>,
        /// Uploaded paths, in order.
        uploads: RefCell<Vec<String>>,
        /// Downloaded paths, in order.
        downloads: RefCell<Vec<String>>,
    }

    impl ProtonBackend for FakeDrive {
        async fn list_shared_folder(&self, _: &str) -> Result<Vec<RemoteEntry>> {
            Ok(self
                .files
                .borrow()
                .keys()
                .cloned()
                .map(|path| RemoteEntry {
                    uid: path.clone(),
                    plaintext_size: None,
                    path,
                })
                .collect())
        }

        async fn download_file_stream(
            &self,
            _: &str,
            path: &str,
            writer: &mut dyn Write,
            _: Option<&mut RateLimiter<'_>>,
        ) -> Result<()> {
            self.downloads.borrow_mut().push(path.to_owned());
            writer.write_all(self.files.borrow().get(path).context("missing file")?)?;
            Ok(())
        }

        async fn upload_file(
            &self,
            source: &Path,
            directory: &str,
            _: ConflictStrategy,
        ) -> Result<()> {
            let directory = directory
                .strip_prefix("/my-files/Test")
                .context("unexpected folder")?;
            let name = source
                .file_name()
                .and_then(|name| name.to_str())
                .context("expected filename")?;
            let path = format!("{directory}/{name}")
                .trim_start_matches('/')
                .to_owned();
            ensure!(
                self.fail_upload.borrow().as_deref() != Some(&path),
                "simulated upload failure"
            );
            self.files
                .borrow_mut()
                .insert(path.clone(), std::fs::read(source)?);
            self.uploads.borrow_mut().push(path);
            Ok(())
        }
    }

    /// Plans and applies a full publish.
    async fn publish(
        backend: &FakeDrive,
        catalog: &AdminCatalog,
        mods_root: &Path,
        shared_root: &str,
        share_url: &str,
        last_updated: &str,
        append: bool,
    ) -> Result<()> {
        let plan = plan_files(
            backend,
            catalog.clone(),
            mods_root,
            shared_root,
            share_url,
            last_updated,
            append,
        )
        .await?;
        apply(backend, &plan, shared_root).await
    }

    /// Plans and applies a preset-only publish.
    async fn publish_presets(
        backend: &FakeDrive,
        catalog: &AdminCatalog,
        shared_root: &str,
        share_url: &str,
    ) -> Result<()> {
        let plan = plan_presets(backend, catalog.clone(), shared_root, share_url).await?;
        apply(backend, &plan, shared_root).await
    }

    /// Writes one mod file and returns a catalog that shares it in one preset.
    fn single_mod_catalog(root: &Path) -> Result<AdminCatalog> {
        std::fs::write(root.join("solo.ba2"), b"solo")?;
        let (sha256, size_bytes) = hash_reader(&b"solo"[..])?;
        Ok(AdminCatalog {
            schema_version: 1,
            extra_files: BTreeMap::new(),
            apps: BTreeMap::new(),
            mod_lists: BTreeMap::from([(
                "rotation".into(),
                ModList {
                    name: "Rotation".into(),
                    description: None,
                    mod_ids: vec!["solo".into()],
                },
            )]),
            mods: BTreeMap::from([(
                "solo".to_owned(),
                CatalogMod {
                    name: "Solo".to_owned(),
                    version: Some("1.0.0".to_owned()),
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
                    files: BTreeMap::from([(
                        "solo.ba2".to_owned(),
                        CatalogFile {
                            source: None,
                            sha256,
                            size_bytes,
                            upload: true,
                            update_policy: UpdatePolicy::Overwrite,
                        },
                    )]),
                },
            )]),
        })
    }

    /// A preview describes each write and makes none.
    #[tokio::test]
    async fn preview_lists_every_write_without_touching_the_share() -> Result<()> {
        let root = tempfile::tempdir()?;
        let catalog = single_mod_catalog(root.path())?;
        let drive = FakeDrive::default();
        let plan = plan_files(
            &drive,
            catalog,
            root.path(),
            "/my-files/Test",
            "viewer",
            "2026-12-01T00:00:00Z",
            true,
        )
        .await?;
        assert!(drive.uploads.borrow().is_empty());
        assert!(drive.files.borrow().is_empty());
        let text = plan.lines.join("\n");
        assert!(text.contains("Nothing has been written yet."));
        assert!(text.contains("New public catalog"));
        assert!(text.contains("New Solo 1.0.0 · 1 files"));
        assert!(text.contains("Files · upload 1 (4 B) · verify 0 already on Drive"));
        let (sha256, _) = hash_reader(&b"solo"[..])?;
        assert!(text.contains(&format!("Upload mods/{sha256}/solo.ba2 · 4 B")));
        assert!(text.contains("New preset Rotation (1 mods)"));
        Ok(())
    }

    /// A plan is refused once the share no longer matches its preview.
    #[tokio::test]
    async fn refuses_a_preview_after_the_share_changes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let catalog = single_mod_catalog(root.path())?;
        let drive = FakeDrive::default();
        let plan = plan_files(
            &drive,
            catalog,
            root.path(),
            "/my-files/Test",
            "viewer",
            "2026-12-01T00:00:00Z",
            true,
        )
        .await?;
        drive
            .files
            .borrow_mut()
            .insert("mods/solo.ba2".into(), b"other".to_vec());
        let error = apply(&drive, &plan, "/my-files/Test")
            .await
            .err()
            .context("expected a stale preview")?;
        assert!(error.to_string().contains("changed after the preview"));
        assert!(drive.uploads.borrow().is_empty());
        assert!(!drive.files.borrow().contains_key(MANIFEST_FILENAME));
        Ok(())
    }

    /// A standalone file is verified after upload and not uploaded again when it matches.
    #[tokio::test]
    async fn verifies_extra_upload_and_skips_a_matching_public_copy() -> Result<()> {
        let root = tempfile::tempdir()?;
        let source = root.path().join("example.ini");
        std::fs::write(&source, b"[example]")?;
        let (sha256, size_bytes) = hash_reader(File::open(&source)?)?;
        let extra = extra::Upload {
            source,
            remote_path: "extra/Configs/example.ini".to_owned(),
            sha256,
            size_bytes,
        };
        let drive = FakeDrive::default();
        let files = [extra];
        upload_extras(
            &drive,
            "viewer",
            "/my-files/Test",
            &files,
            &BTreeSet::new(),
            true,
        )
        .await?;
        let existing = BTreeSet::from(["extra/Configs/example.ini"]);
        upload_extras(&drive, "viewer", "/my-files/Test", &files, &existing, true).await?;
        assert_eq!(*drive.uploads.borrow(), ["extra/Configs/example.ini"]);
        assert!(!drive.files.borrow().contains_key(MANIFEST_FILENAME));
        Ok(())
    }

    /// Writes a library file and returns its catalog entry.
    fn catalog_file(root: &Path, name: &str, contents: &[u8]) -> Result<CatalogFile> {
        let path = root.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, contents)?;
        let (sha256, size_bytes) = hash_reader(contents)?;
        Ok(CatalogFile {
            source: None,
            sha256,
            size_bytes,
            upload: true,
            update_policy: UpdatePolicy::Overwrite,
        })
    }

    /// Builds a shared mod with the given files.
    fn catalog_mod(name: &str, files: BTreeMap<String, CatalogFile>) -> CatalogMod {
        CatalogMod {
            name: name.to_owned(),
            version: Some("1.0.0".to_owned()),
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
        }
    }

    /// Parses the manifest in the fake share.
    fn published(drive: &FakeDrive) -> Result<Manifest> {
        Ok(serde_json::from_slice(
            &drive.files.borrow()[MANIFEST_FILENAME],
        )?)
    }

    /// A failed upload leaves no manifest, a retry reuses finished files, and private data is never
    /// published.
    #[tokio::test]
    async fn retries_an_incomplete_bundle_and_uploads_the_manifest_last() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut files = BTreeMap::new();
        files.insert(
            "test.ba2".to_owned(),
            catalog_file(root.path(), "test.ba2", b"test.ba2")?,
        );
        let mut config = catalog_file(root.path(), "library/local.ini", b"test.ini")?;
        config.source = Some("library/local.ini".into());
        files.insert("test.ini".to_owned(), config);
        let mut catalog = AdminCatalog {
            schema_version: 1,
            extra_files: BTreeMap::new(),
            apps: BTreeMap::new(),
            mod_lists: BTreeMap::from([(
                "rotation".into(),
                ModList {
                    name: "Rotation".into(),
                    description: Some("Private publishing notes".into()),
                    mod_ids: vec!["private".into(), "test".into()],
                },
            )]),
            mods: BTreeMap::from([("test".to_owned(), catalog_mod("Test", files))]),
        };
        let mut private = catalog.mods["test"].clone();
        private.shared = false;
        catalog.mods.insert("private".into(), private);
        let ba2 = plan::remote_path(&catalog.mods["test"].files["test.ba2"].sha256, "test.ba2");
        let ini = plan::remote_path(&catalog.mods["test"].files["test.ini"].sha256, "test.ini");

        let drive = FakeDrive::default();
        drive.fail_upload.replace(Some(ini.clone()));
        let publish_test = || {
            publish(
                &drive,
                &catalog,
                root.path(),
                "/my-files/Test",
                "viewer",
                "2026-11-30T00:00:00Z",
                false,
            )
        };
        assert!(publish_test().await.is_err());
        assert!(!drive.files.borrow().contains_key(MANIFEST_FILENAME));

        drive.fail_upload.replace(None);
        publish_test().await?;
        assert_eq!(
            *drive.uploads.borrow(),
            [ba2.as_str(), ini.as_str(), MANIFEST_FILENAME]
        );
        let remote_manifest = published(&drive)?;
        assert_eq!(remote_manifest.mods.len(), 1);
        assert_eq!(remote_manifest.mods[0].files.len(), 2);
        assert_eq!(drive.files.borrow()[&ini], b"test.ini");
        assert_eq!(
            remote_manifest.presets[1].mod_ids,
            Some(vec!["test".into()])
        );
        assert!(
            !drive.files.borrow()[MANIFEST_FILENAME]
                .windows(b"Private publishing notes".len())
                .any(|bytes| bytes == b"Private publishing notes")
        );
        assert!(publish_test().await.is_err());
        assert_eq!(drive.uploads.borrow().len(), 3);
        Ok(())
    }

    /// App builds publish, replace, and unpublish, and a build changed since `app-set` is refused.
    #[tokio::test]
    async fn publishes_app_builds_and_replaces_a_changed_build() -> Result<()> {
        let root = tempfile::tempdir()?;
        let builds = tempfile::tempdir()?;
        let mut catalog = single_mod_catalog(root.path())?;
        let shared = "/my-files/Test";
        let drive = FakeDrive::default();
        publish(
            &drive,
            &catalog,
            root.path(),
            shared,
            "viewer",
            "2026-12-01T00:00:00Z",
            true,
        )
        .await?;
        let linux = builds.path().join("b-for-brahmin");
        std::fs::write(&linux, b"elf 1")?;
        crate::apps::set(
            &root.path().join("admin_catalog.json"),
            "b-for-brahmin",
            crate::apps::AppChange {
                name: Some("B for Brahmin".into()),
                version: Some("1".into()),
                files: vec![(brahmin_core::manifest::Platform::Linux, linux.clone())],
                ..Default::default()
            },
        )?;
        let saved: AdminCatalog = crate::store::read_json(&root.path().join("admin_catalog.json"))?;
        catalog.apps = saved.apps;

        drive.uploads.borrow_mut().clear();
        publish(
            &drive,
            &catalog,
            root.path(),
            shared,
            "viewer",
            "2026-12-02T00:00:00Z",
            true,
        )
        .await?;
        let first = published(&drive)?;
        let app_path = first.apps[0].files[0].file.path.clone();
        assert!(app_path.starts_with("apps/"));
        assert_eq!(drive.files.borrow()[&app_path], b"elf 1");
        assert_eq!(drive.uploads.borrow().len(), 2, "the build and the catalog");

        std::fs::write(&linux, b"elf 2")?;
        let stale = plan_files(
            &drive,
            catalog.clone(),
            root.path(),
            shared,
            "viewer",
            "2026-12-03T00:00:00Z",
            true,
        )
        .await;
        assert!(
            stale
                .err()
                .is_some_and(|error| error.to_string().contains("set the app again"))
        );
        let app = catalog.apps.get_mut("b-for-brahmin").context("app")?;
        let (sha256, size_bytes) = hash_reader(&b"elf 2"[..])?;
        app.files[0].sha256 = sha256;
        app.files[0].size_bytes = size_bytes;
        app.version = "2".into();
        let plan = plan_files(
            &drive,
            catalog.clone(),
            root.path(),
            shared,
            "viewer",
            "2026-12-03T00:00:00Z",
            true,
        )
        .await?;
        assert!(
            plan.lines
                .iter()
                .any(|line| line == "  Update app B for Brahmin 1 → 2")
        );
        assert!(plan.lines.iter().any(|line| line.contains("Replace apps/")));
        assert!(
            plan.lines
                .iter()
                .any(|line| line == &format!("  {app_path}"))
        );
        apply(&drive, &plan, shared).await?;
        let second = published(&drive)?;
        assert_ne!(second.apps[0].files[0].file.path, app_path);

        catalog.apps.get_mut("b-for-brahmin").context("app")?.shared = false;
        publish(
            &drive,
            &catalog,
            root.path(),
            shared,
            "viewer",
            "2026-12-04T00:00:00Z",
            true,
        )
        .await?;
        assert!(published(&drive)?.apps.is_empty());
        assert_eq!(published(&drive)?.mods.len(), 1);
        Ok(())
    }

    /// Changed files get new paths, removed files stay on Drive, unchanged files are not
    /// downloaded, and rollback needs the old files.
    #[tokio::test]
    async fn replaces_changed_files_at_new_paths_and_removes_unshared_mods() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut catalog = AdminCatalog {
            schema_version: 1,
            extra_files: BTreeMap::new(),
            apps: BTreeMap::new(),
            mod_lists: BTreeMap::new(),
            mods: BTreeMap::from([
                (
                    "keep".to_owned(),
                    catalog_mod(
                        "Keep",
                        BTreeMap::from([(
                            "keep.ba2".to_owned(),
                            catalog_file(root.path(), "keep.ba2", b"v1")?,
                        )]),
                    ),
                ),
                (
                    "gone".to_owned(),
                    catalog_mod(
                        "Gone",
                        BTreeMap::from([(
                            "gone.ba2".to_owned(),
                            catalog_file(root.path(), "gone.ba2", b"gone")?,
                        )]),
                    ),
                ),
            ]),
        };
        let drive = FakeDrive::default();
        let shared = "/my-files/Test";
        publish(
            &drive,
            &catalog,
            root.path(),
            shared,
            "viewer",
            "2026-12-01T00:00:00Z",
            true,
        )
        .await?;
        let first = published(&drive)?;
        let old_keep = first
            .mods
            .iter()
            .find(|entry| entry.id == "keep")
            .context("keep")?
            .files[0]
            .path
            .clone();
        let gone_path = first
            .mods
            .iter()
            .find(|entry| entry.id == "gone")
            .context("gone")?
            .files[0]
            .path
            .clone();

        drive.downloads.borrow_mut().clear();
        drive.uploads.borrow_mut().clear();
        publish(
            &drive,
            &catalog,
            root.path(),
            shared,
            "viewer",
            "2026-12-01T01:00:00Z",
            true,
        )
        .await?;
        assert_eq!(*drive.uploads.borrow(), [MANIFEST_FILENAME]);
        assert!(
            drive
                .downloads
                .borrow()
                .iter()
                .all(|path| path == MANIFEST_FILENAME),
            "unchanged published files are not downloaded again"
        );

        catalog.mods.get_mut("keep").context("keep")?.files.insert(
            "keep.ba2".to_owned(),
            catalog_file(root.path(), "keep.ba2", b"v2")?,
        );
        catalog.mods.get_mut("gone").context("gone")?.shared = false;
        let plan = plan_files(
            &drive,
            catalog.clone(),
            root.path(),
            shared,
            "viewer",
            "2026-12-01T02:00:00Z",
            true,
        )
        .await?;
        let text = plan.lines.join("\n");
        let new_keep =
            plan::remote_path(&catalog.mods["keep"].files["keep.ba2"].sha256, "keep.ba2");
        assert!(text.contains(&format!("Replace {new_keep}")));
        assert!(text.contains("Remove Gone 1.0.0"));
        assert!(text.contains("No longer in the catalog · 2 files stay on Drive"));
        drive.uploads.borrow_mut().clear();
        apply(&drive, &plan, shared).await?;
        assert_eq!(
            *drive.uploads.borrow(),
            [new_keep.as_str(), MANIFEST_FILENAME]
        );
        let second = published(&drive)?;
        assert_eq!(second.mods.len(), 1);
        assert_eq!(second.mods[0].files[0].path, new_keep);
        assert_eq!(drive.files.borrow()[&old_keep], b"v1");
        assert!(drive.files.borrow().contains_key(&gone_path));

        let rollback = plan_rollback(
            &drive,
            catalog.clone(),
            shared,
            "viewer",
            "saved.json",
            first.clone(),
            "2026-12-01T03:00:00Z",
        )
        .await?;
        assert!(rollback.lines[0].contains("2026-12-01T00:00:00Z"));
        apply(&drive, &rollback, shared).await?;
        let restored = published(&drive)?;
        assert_eq!(restored.mods, first.mods);
        assert_eq!(restored.last_updated, "2026-12-01T03:00:00Z");

        #[cfg(feature = "gui")]
        {
            let access = ShareAccess {
                link: "viewer".into(),
                password: String::new(),
            };
            let inventory = crate::remote::inspect_backend(&drive, &access).await?;
            let unreferenced: Vec<_> = inventory
                .unreferenced()
                .into_iter()
                .map(|target| target.label)
                .collect();
            assert_eq!(unreferenced, [new_keep.as_str()]);
        }

        drive.files.borrow_mut().remove(&old_keep);
        let error = plan_rollback(
            &drive,
            catalog,
            shared,
            "viewer",
            "saved.json",
            first,
            "2026-12-01T04:00:00Z",
        )
        .await
        .err()
        .context("expected missing files to block the rollback")?;
        assert!(error.to_string().contains("no longer on Drive"));
        Ok(())
    }

    /// A preset-only publish uploads nothing but the manifest.
    #[tokio::test]
    async fn publishes_preset_changes_without_touching_mod_files() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut catalog = single_mod_catalog(root.path())?;
        let drive = FakeDrive::default();
        publish(
            &drive,
            &catalog,
            root.path(),
            "/my-files/Test",
            "viewer",
            "2026-12-01T00:00:00Z",
            true,
        )
        .await?;
        let before = published(&drive)?;
        catalog.mod_lists.clear();
        drive.uploads.borrow_mut().clear();
        publish_presets(&drive, &catalog, "/my-files/Test", "viewer").await?;
        let after = published(&drive)?;
        assert_eq!(after.presets.len(), 1);
        assert_eq!(after.mods, before.mods);
        assert_eq!(*drive.uploads.borrow(), [MANIFEST_FILENAME]);
        Ok(())
    }
}
