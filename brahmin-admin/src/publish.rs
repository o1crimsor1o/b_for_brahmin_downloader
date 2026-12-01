use std::{collections::BTreeSet, env, fs::File, io, path::Path};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    backend::{ConflictStrategy, ProtonBackend},
    catalog::AdminCatalog,
    integrity::HashingWriter,
    manifest::MANIFEST_FILENAME,
};

use crate::{drive::CliBackend, drive_path, plan};

pub async fn initial(
    catalog: &AdminCatalog,
    mods_root: &Path,
    shared_root: &str,
    last_updated: &str,
) -> Result<()> {
    drive_path(shared_root)?;
    let share_url = env::var("BRAHMIN_SHARE_URL").context("set BRAHMIN_SHARE_URL")?;
    let password = env::var("BRAHMIN_SHARE_PASSWORD").ok();
    let backend = CliBackend::new(password);
    publish(
        &backend,
        catalog,
        mods_root,
        shared_root,
        &share_url,
        last_updated,
    )
    .await
}

async fn publish(
    backend: &impl ProtonBackend,
    catalog: &AdminCatalog,
    mods_root: &Path,
    shared_root: &str,
    share_url: &str,
    last_updated: &str,
) -> Result<()> {
    ensure!(
        !last_updated.trim().is_empty(),
        "provide a manifest timestamp"
    );
    let root = mods_root
        .canonicalize()
        .context("opening local mods root")?;
    let (mut manifest, _) = plan::prepare(catalog, None)?;
    ensure!(
        !manifest.mods.is_empty(),
        "catalog contains no selected shared files"
    );
    manifest.last_updated = last_updated.to_owned();
    plan::validate_sources(&manifest, &root)?;

    let files: Vec<_> = manifest
        .mods
        .iter()
        .flat_map(|entry| &entry.files)
        .collect();
    let expected: BTreeSet<_> = files.iter().map(|file| file.path.as_str()).collect();
    let existing = backend.list_shared_folder(share_url).await?;
    for entry in &existing {
        ensure!(
            expected.contains(entry.path.as_str()),
            "initial publish requires a fresh share or files from an earlier attempt; found {:?}",
            entry.path
        );
    }
    let existing: BTreeSet<_> = existing.iter().map(|entry| entry.path.as_str()).collect();
    for file in &files {
        if existing.contains(file.path.as_str()) {
            verify_remote(backend, share_url, &file.path, &file.sha256).await?;
        }
    }

    for file in &files {
        if existing.contains(file.path.as_str()) {
            continue;
        }
        let (parent, _) = file
            .path
            .rsplit_once('/')
            .context("expected a mod subfolder")?;
        let source = root.join(&file.filename);
        ensure!(
            source.canonicalize()?.starts_with(&root),
            "source {source:?} resolves outside the mods root"
        );
        backend
            .upload_file(
                &source,
                &format!("{shared_root}/{parent}"),
                ConflictStrategy::Replace,
            )
            .await
            .with_context(|| format!("uploading {:?}", file.path))?;
        verify_remote(backend, share_url, &file.path, &file.sha256).await?;
    }

    let staging = tempfile::tempdir().context("creating manifest staging directory")?;
    let manifest_path = staging.path().join(MANIFEST_FILENAME);
    let output = File::create(&manifest_path)?;
    serde_json::to_writer_pretty(output, &manifest)?;
    backend
        .upload_file(&manifest_path, shared_root, ConflictStrategy::Replace)
        .await
        .context("publishing the public manifest")?;
    let (sha256, _) = brahmin_core::integrity::hash_reader(File::open(&manifest_path)?)?;
    verify_remote(backend, share_url, MANIFEST_FILENAME, &sha256).await?;
    println!("Published and verified {} mod bundles", manifest.mods.len());
    Ok(())
}

async fn verify_remote(
    backend: &impl ProtonBackend,
    share_url: &str,
    path: &str,
    sha256: &str,
) -> Result<()> {
    let mut writer = HashingWriter::new(io::sink());
    backend
        .download_file_stream(share_url, path, &mut writer, None)
        .await
        .with_context(|| format!("verifying {path:?} through the Viewer link"))?;
    ensure!(
        writer.finish().eq_ignore_ascii_case(sha256),
        "remote hash mismatch for {path:?}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, collections::BTreeMap, io::Write};

    use brahmin_core::{
        backend::{RateLimiter, RemoteEntry},
        catalog::{CatalogFile, CatalogMod},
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
                .map(|path| RemoteEntry { path })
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
    async fn retries_an_incomplete_bundle_and_uploads_the_manifest_last() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut files = BTreeMap::new();
        for filename in ["test.ba2", "test.ini"] {
            std::fs::write(root.path().join(filename), filename)?;
            let (sha256, size_bytes) = hash_reader(filename.as_bytes())?;
            files.insert(
                filename.to_owned(),
                CatalogFile {
                    sha256,
                    size_bytes,
                    upload: true,
                    update_policy: UpdatePolicy::Overwrite,
                },
            );
        }
        let catalog = AdminCatalog {
            schema_version: 1,
            mods: BTreeMap::from([(
                "test".to_owned(),
                CatalogMod {
                    name: "Test".to_owned(),
                    version: Some("1.0.0".to_owned()),
                    nexus_url: None,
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
        assert!(publish_test().await.is_err());
        assert_eq!(drive.uploads.borrow().len(), 3);
        Ok(())
    }
}
