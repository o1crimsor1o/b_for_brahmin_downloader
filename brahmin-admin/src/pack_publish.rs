use std::{collections::BTreeMap, fs, io, path::Path};

use anyhow::{Result, ensure};
use brahmin_core::{
    backend::{ConflictStrategy, ProtonBackend},
    integrity::{HashingWriter, hash_reader},
    pack::PackManifest,
    release::{CURRENT_RELEASE_PATH, CurrentRelease, ReleaseState, SignedRelease},
    share_settings::ShareAccess,
};

use crate::{drive::CliBackend, pack_manifest, snapshot::VerifiedSnapshot, store};

pub async fn run(draft_path: &Path, reviewed_path: &Path, seed: &Path, root: &str) -> Result<()> {
    let _lock = store::lock_catalog(seed)?;
    let access = ShareAccess::from_env();
    access.validate("Set BRAHMIN_SHARE_URL to the pack's Viewer link.")?;
    let reviewed: PackManifest = store::read_json(reviewed_path)?;
    let (mut manifest, draft) = pack_manifest::build(draft_path)?;
    ensure!(
        manifest == reviewed,
        "pack files changed since review; generate and review the manifest again"
    );

    let mut seed = crate::read_pack_seed(seed)?;
    let public_key = SignedRelease::public_key_for_seed(&seed);
    let mut backend = CliBackend::new(access.password());
    let root = backend
        .verify_publish_destination(root, &access.link)
        .await?;
    let link = &access.link;
    let listing: BTreeMap<_, _> = backend
        .list_shared_folder(link)
        .await?
        .into_iter()
        .map(|entry| (entry.path, entry.plaintext_size))
        .collect();
    let previous = if listing.contains_key(CURRENT_RELEASE_PATH) {
        let bytes = download_metadata(&backend, link, CURRENT_RELEASE_PATH, 64 * 1024).await?;
        let record: SignedRelease = serde_json::from_slice(&bytes)?;
        Some(record.verify_with_hex_key(&public_key, &manifest.pack_id, None)?)
    } else {
        None
    };

    let mut prior_payloads = BTreeMap::new();
    if let Some(CurrentRelease {
        state:
            ReleaseState::Available {
                manifest_path,
                manifest_sha256,
                ..
            },
        ..
    }) = &previous
        && listing.contains_key(manifest_path)
    {
        let bytes = download_metadata(&backend, link, manifest_path, 16 * 1024 * 1024).await?;
        let (actual, _) = hash_reader(bytes.as_slice())?;
        ensure!(
            actual == *manifest_sha256,
            "current pack manifest hash mismatch"
        );
        let prior: PackManifest = serde_json::from_slice(&bytes)?;
        prior.validate()?;
        ensure!(
            prior.pack_id == manifest.pack_id,
            "current manifest is for a different pack"
        );
        if prior.files == manifest.files
            && prior.archives == manifest.archives
            && prior.nsfw_mods == manifest.nsfw_mods
        {
            manifest.version.clone_from(&prior.version);
        }
        prior_payloads.extend(
            prior
                .files
                .into_iter()
                .map(|file| (file.sha256, file.size_bytes)),
        );
    }

    let manifest_bytes = serde_json::to_vec(&manifest)?;
    let (manifest_sha256, _) = hash_reader(manifest_bytes.as_slice())?;
    let manifest_path = format!("pack/releases/{manifest_sha256}.json");
    let state = ReleaseState::Available {
        version: manifest.version.clone(),
        manifest_path: manifest_path.clone(),
        manifest_sha256: manifest_sha256.clone(),
        minimum_installer_version: "0.23.0".into(),
    };
    let unchanged = previous
        .as_ref()
        .is_some_and(|record| record.state == state);
    let publication = previous.as_ref().map_or(0, |record| record.publication);
    let release = CurrentRelease {
        pack_id: manifest.pack_id.clone(),
        publication: if unchanged {
            publication
        } else {
            publication
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("publication number exhausted"))?
        },
        state,
    };
    let signed = SignedRelease::sign_with_seed(&release, &seed);
    seed.fill(0);
    let signed = signed?;
    let mut verified = std::collections::BTreeSet::new();
    let parent = draft_path.parent().unwrap_or(Path::new("."));
    for (file, source) in manifest.files.iter().zip(draft.files) {
        if !verified.insert(&file.sha256) {
            continue;
        }
        let remote = file.payload_path();
        if prior_payloads.get(&file.sha256) == Some(&file.size_bytes)
            && listing.get(&remote) == Some(&Some(file.size_bytes))
        {
            continue;
        }
        if listing.contains_key(&remote)
            && remote_matches(&backend, link, &remote, &file.sha256).await?
        {
            continue;
        }
        let snapshot = VerifiedSnapshot::create_named(
            &parent.join(source.source),
            file.sha256.as_ref(),
            &file.sha256,
            file.size_bytes,
        )?;
        backend
            .upload_file(
                &snapshot.path,
                &format!("{root}/pack/payloads"),
                ConflictStrategy::Replace,
            )
            .await?;
        ensure!(
            remote_matches(&backend, link, &remote, &file.sha256).await?,
            "payload verification failed: {remote}"
        );
    }
    if !listing.contains_key(&manifest_path)
        || !remote_matches(&backend, link, &manifest_path, &manifest_sha256).await?
    {
        upload_metadata(&backend, &root, &manifest_path, &manifest_bytes).await?;
        ensure!(
            remote_matches(&backend, link, &manifest_path, &manifest_sha256).await?,
            "manifest verification failed"
        );
    }
    if unchanged {
        println!("Publication {publication} is already current.");
        return Ok(());
    }
    upload_metadata(
        &backend,
        &root,
        CURRENT_RELEASE_PATH,
        &serde_json::to_vec(&signed)?,
    )
    .await?;
    let promoted = download_metadata(&backend, link, CURRENT_RELEASE_PATH, 64 * 1024).await?;
    let promoted: SignedRelease = serde_json::from_slice(&promoted)?;
    ensure!(
        promoted.verify_with_hex_key(&public_key, &manifest.pack_id, previous.as_ref())? == release,
        "current release verification failed"
    );
    println!(
        "Published pack {} as publication {}.",
        manifest.version, release.publication
    );
    Ok(())
}

async fn remote_matches(
    backend: &impl ProtonBackend,
    link: &str,
    path: &str,
    sha256: &str,
) -> Result<bool> {
    let mut writer = HashingWriter::new(io::sink());
    backend
        .download_file_stream(link, path, &mut writer, None)
        .await?;
    Ok(writer.finish() == sha256)
}

async fn download_metadata(
    backend: &impl ProtonBackend,
    link: &str,
    path: &str,
    mut remaining: usize,
) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut limit = |size| {
        remaining = remaining
            .checked_sub(size)
            .ok_or_else(|| io::Error::other("release record exceeds size limit"))?;
        Ok(())
    };
    backend
        .download_file_stream(link, path, &mut bytes, Some(&mut limit))
        .await?;
    Ok(bytes)
}

async fn upload_metadata(
    backend: &impl ProtonBackend,
    root: &str,
    path: &str,
    bytes: &[u8],
) -> Result<()> {
    let (directory, name) = path
        .rsplit_once('/')
        .expect("pack metadata has a parent directory");
    let staging = store::private_staging()?;
    let local = staging.path().join(name);
    fs::write(&local, bytes)?;
    backend
        .upload_file(
            &local,
            &format!("{root}/{directory}"),
            ConflictStrategy::Replace,
        )
        .await
}
