use std::{collections::BTreeSet, fs::File, io, path::Path};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    backend::{ConflictStrategy, ProtonBackend},
    catalog::AdminCatalog,
    integrity::HashingWriter,
    manifest::{MANIFEST_FILENAME, Manifest, validate_destinations},
    share_settings::ShareAccess,
};

use crate::{drive::CliBackend, drive_path, extra, plan, snapshot::VerifiedSnapshot};

pub async fn initial(
    catalog: &AdminCatalog,
    mods_root: &Path,
    shared_root: &str,
    last_updated: &str,
) -> Result<()> {
    let access = cli_share_access()?;
    run(
        catalog,
        mods_root,
        shared_root,
        last_updated,
        false,
        &access,
    )
    .await
}

pub async fn selected(
    catalog: &AdminCatalog,
    mods_root: &Path,
    shared_root: &str,
    access: &ShareAccess,
) -> Result<()> {
    run(
        catalog,
        mods_root,
        shared_root,
        &crate::selection::timestamp()?,
        true,
        access,
    )
    .await
}

async fn run(
    catalog: &AdminCatalog,
    mods_root: &Path,
    shared_root: &str,
    last_updated: &str,
    append: bool,
    access: &ShareAccess,
) -> Result<()> {
    let (backend, verified_root) = verified_destination(shared_root, access).await?;
    publish(
        &backend,
        catalog,
        mods_root,
        &verified_root,
        &access.link,
        last_updated,
        append,
    )
    .await
}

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

#[cfg(any(feature = "gui", feature = "tui"))]
pub async fn presets_only(catalog: &AdminCatalog, root: &str, access: &ShareAccess) -> Result<()> {
    let (backend, verified_root) = verified_destination(root, access).await?;
    publish_presets(&backend, catalog, &verified_root, &access.link).await
}

#[cfg(any(feature = "gui", feature = "tui", test))]
async fn publish_presets(
    backend: &impl ProtonBackend,
    catalog: &AdminCatalog,
    root: &str,
    link: &str,
) -> Result<()> {
    catalog.validate_mod_lists()?;
    let (mut manifest, hash) = read_public_manifest(backend, link)
        .await
        .context("Preset-only publishing needs an existing public catalog. To publish a new catalog, include selected files.")?;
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
    let mut presets = plan::catalog_presets(catalog, public_ids);
    plan::retain_legacy_presets(&mut presets, &manifest.presets);
    manifest.presets = presets;
    manifest.last_updated = crate::selection::timestamp()?;
    manifest.validate()?;
    write_public_manifest(backend, root, link, &manifest, Some(&hash)).await
}

async fn publish(
    backend: &impl ProtonBackend,
    catalog: &AdminCatalog,
    mods_root: &Path,
    shared_root: &str,
    share_url: &str,
    last_updated: &str,
    append: bool,
) -> Result<()> {
    ensure!(
        !last_updated.trim().is_empty(),
        "provide a manifest timestamp"
    );
    let root = mods_root
        .canonicalize()
        .context("opening local mods root")?;
    let (mut manifest, _) = plan::prepare(catalog, None)?;
    let extras = extra::prepare(catalog, mods_root)?;
    ensure!(
        !manifest.mods.is_empty() || !extras.is_empty(),
        "catalog contains no selected shared files"
    );
    manifest.last_updated = last_updated.to_owned();
    plan::validate_sources(catalog, &manifest, &root)?;

    let files: Vec<_> = manifest
        .mods
        .iter()
        .flat_map(|entry| entry.files.iter().map(|file| (entry.id.as_str(), file)))
        .collect();
    let expected: BTreeSet<_> = files
        .iter()
        .map(|(_, file)| file.path.as_str())
        .chain(extras.iter().map(|file| file.remote_path.as_str()))
        .collect();
    let existing = backend.list_shared_folder(share_url).await?;
    let baseline = if append && existing.iter().any(|entry| entry.path == MANIFEST_FILENAME) {
        let (previous, hash) = read_public_manifest(backend, share_url).await?;
        let paths = existing
            .iter()
            .map(|entry| entry.path.as_str())
            .filter(|path| !expected.contains(path));
        validate_destinations(
            paths
                .map(|path| ("current share", path))
                .chain(expected.iter().map(|path| ("selected files", *path))),
        )?;
        Some((previous, hash))
    } else {
        for entry in &existing {
            ensure!(
                expected.contains(entry.path.as_str()),
                "publishing without an existing manifest requires a fresh share; found {:?}",
                entry.path
            );
        }
        None
    };
    let merged = baseline
        .as_ref()
        .map(|(previous, _)| merge_additions(&manifest, previous))
        .transpose()?;
    let existing: BTreeSet<_> = existing.iter().map(|entry| entry.path.as_str()).collect();
    for (_, file) in &files {
        if existing.contains(file.path.as_str()) {
            verify_remote(backend, share_url, &file.path, &file.sha256).await?;
        }
    }

    for (id, file) in &files {
        if existing.contains(file.path.as_str()) {
            continue;
        }
        let (parent, _) = file
            .path
            .rsplit_once('/')
            .context("expected a mod subfolder")?;
        let source = root.join(plan::source_path(catalog, id, &file.filename)?);
        let canonical_source = source.canonicalize()?;
        ensure!(
            canonical_source == source,
            "source {source:?} traverses a symbolic link"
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

    upload_extras(backend, share_url, shared_root, &extras, &existing, false).await?;

    write_public_manifest(
        backend,
        shared_root,
        share_url,
        &merged.unwrap_or(manifest),
        baseline.as_ref().map(|(_, hash)| hash.as_str()),
    )
    .await
}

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

pub(crate) async fn read_public_manifest(
    backend: &impl ProtonBackend,
    url: &str,
) -> Result<(Manifest, String)> {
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
    Ok((manifest, hash))
}

fn merge_additions(selected: &Manifest, previous: &Manifest) -> Result<Manifest> {
    let mut merged = previous.clone();
    merged.last_updated.clone_from(&selected.last_updated);
    merged.presets.clone_from(&selected.presets);
    plan::retain_legacy_presets(&mut merged.presets, &previous.presets);
    for entry in &selected.mods {
        if let Some(old) = merged.mods.iter_mut().find(|old| old.id == entry.id) {
            let mut updated = entry.clone();
            for old_file in &old.files {
                if let Some(file) = entry
                    .files
                    .iter()
                    .find(|file| file.path.eq_ignore_ascii_case(&old_file.path))
                {
                    ensure!(
                        file.filename == old_file.filename
                            && file.path == old_file.path
                            && file.size_bytes == old_file.size_bytes
                            && file.sha256.eq_ignore_ascii_case(&old_file.sha256),
                        "published mod {:?} has changed file {:?}; file replacement is not supported",
                        entry.id,
                        old_file.path,
                    );
                } else {
                    updated.files.push(old_file.clone());
                }
            }
            *old = updated;
        } else {
            merged.mods.push(entry.clone());
        }
    }
    merged.validate()?;
    plan::validate_remote_paths(&merged)?;
    Ok(merged)
}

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

async fn remote_hash(backend: &impl ProtonBackend, share_url: &str, path: &str) -> Result<String> {
    let mut writer = HashingWriter::new(io::sink());
    backend
        .download_file_stream(share_url, path, &mut writer, None)
        .await
        .with_context(|| format!("verifying {path:?} through the Viewer link"))?;
    Ok(writer.finish())
}

pub fn cli_share_access() -> Result<ShareAccess> {
    let access = ShareAccess::from_env();
    access.validate("Set BRAHMIN_SHARE_URL in the shell, or use Settings in the GUI or TUI.")?;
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

    #[derive(Default)]
    struct FakeDrive {
        files: RefCell<BTreeMap<String, Vec<u8>>>,
        fail_upload: RefCell<Option<String>>,
        uploads: RefCell<Vec<String>>,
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

    #[tokio::test]
    async fn retries_an_incomplete_bundle_and_uploads_the_manifest_last() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut files = BTreeMap::new();
        std::fs::create_dir(root.path().join("library"))?;
        for (filename, source) in [("test.ba2", None), ("test.ini", Some("library/local.ini"))] {
            std::fs::write(root.path().join(source.unwrap_or(filename)), filename)?;
            let (sha256, size_bytes) = hash_reader(filename.as_bytes())?;
            files.insert(
                filename.to_owned(),
                CatalogFile {
                    source: source.map(str::to_owned),
                    sha256,
                    size_bytes,
                    upload: true,
                    update_policy: UpdatePolicy::Overwrite,
                },
            );
        }
        let mut catalog = AdminCatalog {
            schema_version: 1,
            extra_files: BTreeMap::new(),
            mod_lists: BTreeMap::from([(
                "rotation".into(),
                ModList {
                    name: "Rotation".into(),
                    description: Some("Private publishing notes".into()),
                    mod_ids: vec!["private".into(), "test".into()],
                },
            )]),
            mods: BTreeMap::from([(
                "test".to_owned(),
                CatalogMod {
                    name: "Test".to_owned(),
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
                },
            )]),
        };
        let mut private = catalog.mods["test"].clone();
        private.shared = false;
        catalog.mods.insert("private".into(), private);
        let drive = FakeDrive::default();
        drive.fail_upload.replace(Some("mods/test.ini".to_owned()));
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
            ["mods/test.ba2", "mods/test.ini", MANIFEST_FILENAME]
        );
        let remote_manifest: Manifest =
            serde_json::from_slice(&drive.files.borrow()[MANIFEST_FILENAME])?;
        assert_eq!(remote_manifest.mods[0].files.len(), 2);
        assert_eq!(drive.files.borrow()["mods/test.ini"], b"test.ini");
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

        let mut additions = catalog.clone();
        let mut entry = additions
            .mods
            .remove("test")
            .context("missing fixture mod")?;
        entry.files.clear();
        let added = "bonus.ba2";
        std::fs::write(root.path().join(added), added)?;
        let (sha256, size_bytes) = hash_reader(added.as_bytes())?;
        entry.files.insert(
            added.to_owned(),
            CatalogFile {
                source: None,
                sha256,
                size_bytes,
                upload: true,
                update_policy: UpdatePolicy::Overwrite,
            },
        );
        additions.mods.insert("bonus".to_owned(), entry);
        additions.mod_lists.clear();
        additions.mod_lists.insert(
            "featured".into(),
            ModList {
                name: "Featured".into(),
                description: None,
                mod_ids: vec!["bonus".into()],
            },
        );
        publish(
            &drive,
            &additions,
            root.path(),
            "/my-files/Test",
            "viewer",
            "2026-12-01T00:00:00Z",
            true,
        )
        .await?;
        let remote_manifest: Manifest =
            serde_json::from_slice(&drive.files.borrow()[MANIFEST_FILENAME])?;
        assert!(remote_manifest.mods.iter().any(|entry| entry.id == "test"));
        assert!(remote_manifest.mods.iter().any(|entry| entry.id == "bonus"));
        assert_eq!(remote_manifest.last_updated, "2026-12-01T00:00:00Z");
        assert_eq!(remote_manifest.presets.len(), 2);
        assert_eq!(remote_manifest.presets[1].label, "Featured");
        assert_eq!(
            remote_manifest.presets[1].mod_ids,
            Some(vec!["bonus".into()])
        );
        assert_eq!(
            &drive.uploads.borrow()[3..],
            ["mods/bonus.ba2", MANIFEST_FILENAME]
        );

        additions.mod_lists.clear();
        std::fs::remove_file(root.path().join(added))?;
        publish_presets(&drive, &additions, "/my-files/Test", "viewer").await?;
        let (updated, _) = read_public_manifest(&drive, "viewer").await?;
        assert_eq!(updated.presets.len(), 1);
        assert_eq!(updated.mods, remote_manifest.mods);
        assert_eq!(&drive.uploads.borrow()[5..], [MANIFEST_FILENAME]);
        assert!(drive.files.borrow().contains_key("mods/bonus.ba2"));

        #[cfg(any(feature = "gui", feature = "tui"))]
        {
            drive.files.borrow_mut().remove("mods/test.ini");
            drive
                .files
                .borrow_mut()
                .insert("extra/unlisted.txt".into(), Vec::new());
            let access = ShareAccess {
                link: "viewer".into(),
                password: String::new(),
            };
            let inventory = crate::remote::inspect_backend(&drive, &access).await?;
            assert!(
                inventory
                    .rows
                    .iter()
                    .any(|row| row.path == "mods/test.ini" && row.target.is_none())
            );
            assert!(
                inventory
                    .rows
                    .iter()
                    .any(|row| row.path == "extra/unlisted.txt" && row.target.is_some())
            );
            let rows: BTreeMap<_, _> = inventory
                .rows
                .into_iter()
                .map(|row| (row.path, row.detail))
                .collect();
            assert!(rows["mods/test.ini"].contains("Missing from Drive"));
            assert!(rows["extra/unlisted.txt"].contains("No catalog entry"));
            assert!(rows["mods/bonus.ba2"].contains("Expected SHA-256"));
            assert_eq!(&drive.uploads.borrow()[5..], [MANIFEST_FILENAME]);
        }

        Ok(())
    }
}
