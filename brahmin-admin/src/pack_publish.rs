use std::{collections::BTreeMap, fs, io, path::Path};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    backend::{ConflictStrategy, ProtonBackend},
    integrity::{HashingWriter, hash_reader},
    pack::PackManifest,
    release::{CURRENT_RELEASE_PATH, CurrentRelease, ReleaseState, SignedRelease},
    share_settings::ShareAccess,
};
use serde::{Deserialize, Serialize};

use crate::{drive::CliBackend, pack_manifest, snapshot::VerifiedSnapshot, store};

pub async fn run(
    draft_path: &Path,
    reviewed_path: &Path,
    seed_file: &Path,
    root: &str,
) -> Result<()> {
    let _lock = store::lock_catalog(seed_file)?;
    let access = ShareAccess::from_env();
    access.validate("Set BRAHMIN_SHARE_URL to the pack's Viewer link.")?;
    let reviewed: PackManifest = store::read_json(reviewed_path)?;
    let (mut manifest, draft) = pack_manifest::build(draft_path)?;
    ensure!(
        manifest == reviewed,
        "pack files changed since review; generate and review the manifest again"
    );

    let mut seed = crate::read_pack_seed(seed_file)?;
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

    let journal_path = journal_path(seed_file, &root, &manifest.pack_id)?;
    let mut journal = load_journal(&journal_path)?;
    journal.observe(previous.as_ref())?;
    store::write_json(&journal_path, &journal, true)?;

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
            && prior.mod_files == manifest.mod_files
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
        minimum_installer_version: if manifest.files.iter().any(|file| {
            let path = file.destination.to_uppercase();
            file.root == brahmin_core::pack::InstallRoot::Game
                && (path == "XSCAL.INI" || path.starts_with("DATA/XSCAL/"))
        }) {
            "0.25.1"
        } else if manifest.mod_files.is_empty() {
            "0.23.0"
        } else {
            "0.25.0"
        }
        .into(),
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
    if let Some(pending) = &journal.pending {
        ensure!(
            pending.intended == release,
            "an earlier promotion is pending; retry the same draft"
        );
    }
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
    journal.pending = Some(Pending {
        expected: previous.clone(),
        intended: release.clone(),
    });
    store::write_json(&journal_path, &journal, true)?;
    promote(
        &backend,
        &root,
        link,
        &public_key,
        &release,
        previous.as_ref(),
        &signed,
    )
    .await?;
    journal.observe(Some(&release))?;
    store::write_json(&journal_path, &journal, true)?;
    println!(
        "Published pack {} as publication {}.",
        manifest.version, release.publication
    );
    Ok(())
}

#[derive(Default, Serialize, Deserialize)]
struct Journal {
    history: Vec<CurrentRelease>,
    #[serde(default)]
    unretained: BTreeMap<u64, u64>,
    pending: Option<Pending>,
}

#[derive(Serialize, Deserialize)]
struct Pending {
    expected: Option<CurrentRelease>,
    intended: CurrentRelease,
}

impl Journal {
    fn observe(&mut self, remote: Option<&CurrentRelease>) -> Result<()> {
        if let Some(pending) = &self.pending {
            if remote == Some(&pending.intended) {
                self.pending = None;
            } else {
                ensure!(
                    remote == pending.expected.as_ref(),
                    "a different release is current; inspect Proton before retrying"
                );
            }
        }
        if let Some(last) = self.history.last() {
            ensure!(
                remote.is_some_and(
                    |current| current.publication > last.publication || current == last
                ),
                "the remote release is missing, stale, or conflicts with publisher history"
            );
        }
        if let Some(remote) = remote
            && self.history.last() != Some(remote)
        {
            self.history.push(remote.clone());
        }
        Ok(())
    }
}

fn journal_path(seed: &Path, share: &str, pack: &str) -> Result<std::path::PathBuf> {
    let mut name = seed.as_os_str().to_os_string();
    let (hash, _) = hash_reader(format!("{share}\n{pack}").as_bytes())?;
    name.push(format!(".{hash}.release-history.json"));
    Ok(name.into())
}

fn load_journal(path: &Path) -> Result<Journal> {
    match fs::File::open(path) {
        Ok(file) => Ok(serde_json::from_reader(file).context("reading pack release history")?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Journal::default()),
        Err(error) => Err(error.into()),
    }
}

async fn promote(
    backend: &impl ProtonBackend,
    root: &str,
    link: &str,
    public_key: &str,
    intended: &CurrentRelease,
    previous: Option<&CurrentRelease>,
    signed: &SignedRelease,
) -> Result<()> {
    let upload = upload_metadata(
        backend,
        root,
        CURRENT_RELEASE_PATH,
        &serde_json::to_vec(signed)?,
    )
    .await;
    // A timeout can occur after the upload committed. The authenticated record is authoritative.
    let bytes = match download_metadata(backend, link, CURRENT_RELEASE_PATH, 64 * 1024).await {
        Ok(bytes) => bytes,
        Err(error) => {
            return upload
                .and(Err(error))
                .context("promotion outcome is pending; retry to verify it");
        }
    };
    let record: SignedRelease = serde_json::from_slice(&bytes)?;
    let remote = record.verify_with_hex_key(public_key, &intended.pack_id, previous)?;
    if remote == *intended {
        return Ok(());
    }
    ensure!(
        Some(&remote) == previous,
        "a different publication is current"
    );
    upload?;
    anyhow::bail!("promotion has not appeared through the Viewer link; retry to verify it")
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

pub enum ReleaseAction {
    History,
    Retire,
    Rollback(u64),
    Forget(u64),
    Cleanup(CleanupMode),
}

pub enum CleanupMode {
    Preview,
    Trash,
    #[cfg(feature = "gui")]
    Reviewed(String),
}

pub async fn manage(
    seed_file: &Path,
    root: &str,
    pack: &str,
    action: ReleaseAction,
    access: &ShareAccess,
    output: &mut impl io::Write,
) -> Result<()> {
    let _lock = store::lock_catalog(seed_file)?;
    access.validate("Provide the pack's Viewer link in Settings or BRAHMIN_SHARE_URL.")?;
    let mut seed = crate::read_pack_seed(seed_file)?;
    let public_key = SignedRelease::public_key_for_seed(&seed);
    let mut backend = CliBackend::new(access.password());
    let requested_root = root;
    let root = backend
        .verify_publish_destination(root, &access.link)
        .await?;
    let link = &access.link;
    let bytes = download_metadata(&backend, link, CURRENT_RELEASE_PATH, 64 * 1024).await?;
    let remote: SignedRelease = serde_json::from_slice(&bytes)?;
    let current = remote.verify_with_hex_key(&public_key, pack, None)?;
    let path = journal_path(seed_file, &root, pack)?;
    let mut journal = load_journal(&path)?;
    journal.observe(Some(&current))?;
    store::write_json(&path, &journal, true)?;

    let state = match action {
        ReleaseAction::History => {
            for release in &journal.history {
                let label = match &release.state {
                    ReleaseState::Available { version, .. } => version,
                    ReleaseState::Unavailable => "unavailable",
                };
                writeln!(
                    output,
                    "{}  {label}{}{}",
                    release.publication,
                    if journal.unretained.contains_key(&release.publication) {
                        " (not retained)"
                    } else {
                        ""
                    },
                    if *release == current {
                        " (current)"
                    } else {
                        ""
                    }
                )?;
            }
            return Ok(());
        }
        ReleaseAction::Forget(publication) => {
            ensure!(
                journal.pending.is_none(),
                "resolve the pending publication first"
            );
            ensure!(
                publication != current.publication,
                "the current release must remain retained"
            );
            ensure!(
                journal
                    .history
                    .iter()
                    .any(|record| record.publication == publication),
                "unknown publication"
            );
            journal
                .unretained
                .entry(publication)
                .or_insert(epoch_seconds()?);
            store::write_json(&path, &journal, true)?;
            writeln!(output, "Publication {publication} is no longer retained.")?;
            return Ok(());
        }
        ReleaseAction::Cleanup(mode) => {
            let report = cleanup(
                &mut backend,
                requested_root,
                link,
                &public_key,
                &current,
                &journal,
                mode,
            )
            .await?;
            output.write_all(report.as_bytes())?;
            return Ok(());
        }
        ReleaseAction::Retire => ReleaseState::Unavailable,
        ReleaseAction::Rollback(publication) => {
            ensure!(
                !journal.unretained.contains_key(&publication),
                "publication is no longer retained"
            );
            let release = journal
                .history
                .iter()
                .find(|item| item.publication == publication)
                .context("publication is absent from local history")?;
            let ReleaseState::Available {
                version,
                manifest_path,
                manifest_sha256,
                ..
            } = &release.state
            else {
                anyhow::bail!("the selected publication has no installable release");
            };
            let bytes = download_metadata(&backend, link, manifest_path, 16 * 1024 * 1024).await?;
            let (hash, _) = hash_reader(bytes.as_slice())?;
            ensure!(
                hash.eq_ignore_ascii_case(manifest_sha256),
                "retained manifest hash mismatch"
            );
            let manifest: PackManifest = serde_json::from_slice(&bytes)?;
            manifest.validate()?;
            ensure!(
                manifest.pack_id == pack && manifest.version == *version,
                "retained manifest belongs to another release"
            );
            let mut verified = std::collections::BTreeSet::new();
            for file in &manifest.files {
                if verified.insert(&file.sha256) {
                    ensure!(
                        remote_matches(&backend, link, &file.payload_path(), &file.sha256).await?,
                        "retained payload is corrupt: {}",
                        file.destination
                    );
                }
            }
            release.state.clone()
        }
    };
    if state == current.state {
        ensure!(
            journal.pending.is_none(),
            "a different promotion is pending; retry that operation first"
        );
        writeln!(
            output,
            "Already current at publication {}.",
            current.publication
        )?;
        return Ok(());
    }
    let intended = CurrentRelease {
        pack_id: pack.into(),
        publication: current
            .publication
            .checked_add(1)
            .context("publication number exhausted")?,
        state,
    };
    if let Some(pending) = &journal.pending {
        ensure!(
            pending.intended == intended,
            "a different promotion is pending; retry that operation first"
        );
    }
    let signed = SignedRelease::sign_with_seed(&intended, &seed);
    seed.fill(0);
    journal.pending = Some(Pending {
        expected: Some(current.clone()),
        intended: intended.clone(),
    });
    store::write_json(&path, &journal, true)?;
    promote(
        &backend,
        &root,
        link,
        &public_key,
        &intended,
        Some(&current),
        &signed?,
    )
    .await?;
    journal.observe(Some(&intended))?;
    store::write_json(&path, &journal, true)?;
    writeln!(
        output,
        "Published release state as publication {}.",
        intended.publication
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use brahmin_core::backend::{RateLimiter, RemoteEntry};
    use std::{cell::RefCell, io::Write, path::PathBuf};

    #[derive(Default)]
    struct LostReply(RefCell<Vec<u8>>);

    impl ProtonBackend for LostReply {
        async fn list_shared_folder(&self, _: &str) -> Result<Vec<RemoteEntry>> {
            Ok(Vec::new())
        }

        async fn upload_file(&self, local: &Path, _: &str, _: ConflictStrategy) -> Result<()> {
            *self.0.borrow_mut() = fs::read(local)?;
            anyhow::bail!("connection closed after remote commit")
        }

        async fn download_file_stream(
            &self,
            _: &str,
            _: &str,
            writer: &mut dyn Write,
            _: Option<&mut RateLimiter<'_>>,
        ) -> Result<()> {
            writer.write_all(&self.0.borrow())?;
            Ok(())
        }
    }

    #[tokio::test]
    async fn recognizes_accepted_promotion_with_lost_reply() -> Result<()> {
        let seed = [1; 32];
        let key = SignedRelease::public_key_for_seed(&seed);
        let intended = CurrentRelease {
            pack_id: "test".into(),
            publication: 1,
            state: ReleaseState::Unavailable,
        };
        let signed = SignedRelease::sign_with_seed(&intended, &seed)?;
        let drive = LostReply::default();
        promote(
            &drive, "/fixture", "fixture", &key, &intended, None, &signed,
        )
        .await?;
        let temp = tempfile::tempdir()?;
        let path: PathBuf = temp.path().join("history.json");
        store::write_json(
            &path,
            &Journal {
                history: vec![],
                unretained: BTreeMap::new(),
                pending: Some(Pending {
                    expected: None,
                    intended: intended.clone(),
                }),
            },
            false,
        )?;
        let mut journal = load_journal(&path)?;
        journal.observe(Some(&intended))?;
        journal.observe(Some(&intended))?;
        assert!(journal.pending.is_none());
        assert_eq!(journal.history, vec![intended]);
        Ok(())
    }
}

fn epoch_seconds() -> Result<u64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs())
}

async fn cleanup(
    backend: &mut CliBackend,
    root: &str,
    link: &str,
    public_key: &str,
    current: &CurrentRelease,
    journal: &Journal,
    mode: CleanupMode,
) -> Result<String> {
    ensure!(
        journal.pending.is_none(),
        "resolve the pending publication before cleanup"
    );
    ensure!(
        journal.history.last() == Some(current)
            && journal
                .history
                .iter()
                .enumerate()
                .all(|(index, record)| record.publication == index as u64 + 1),
        "release history is incomplete; cleanup cannot determine which files are safe"
    );

    let mut objects = BTreeMap::<String, (u64, Option<u64>)>::new();
    for release in &journal.history {
        let ReleaseState::Available {
            manifest_path,
            manifest_sha256,
            version,
            ..
        } = &release.state
        else {
            continue;
        };
        let bytes = download_metadata(backend, link, manifest_path, 16 * 1024 * 1024).await?;
        let (hash, _) = hash_reader(bytes.as_slice())?;
        ensure!(
            hash.eq_ignore_ascii_case(manifest_sha256),
            "release manifest hash mismatch"
        );
        let manifest: PackManifest = serde_json::from_slice(&bytes)?;
        manifest.validate()?;
        ensure!(
            manifest.pack_id == current.pack_id && manifest.version == *version,
            "release manifest identity mismatch"
        );
        let unretained = if release == current {
            None
        } else {
            journal.unretained.get(&release.publication).copied()
        };
        for file in &manifest.files {
            let entry = objects
                .entry(file.payload_path())
                .or_insert((file.size_bytes, unretained));
            ensure!(
                entry.0 == file.size_bytes,
                "release history contains conflicting payload sizes"
            );
            entry.1 = entry.1.zip(unretained).map(|(old, new)| old.max(new));
        }
    }
    let cutoff = epoch_seconds()?.saturating_sub(7 * 24 * 60 * 60);
    let entries = backend.list_shared_folder(link).await?;
    let mut candidates = Vec::new();
    let mut bytes = 0u64;
    for entry in &entries {
        if let Some((size, Some(unretained))) = objects.get(&entry.path)
            && *unretained <= cutoff
        {
            bytes = bytes.checked_add(*size).context("cleanup size overflow")?;
            candidates.push((entry.path.as_str(), entry.uid.as_str()));
        }
    }
    candidates.sort_unstable();
    let mut report = format!("Current publication {}\n", current.publication);
    for (path, _) in &candidates {
        report.push_str(path);
        report.push('\n');
    }
    report.push_str(&format!(
        "{} payloads, {bytes} bytes eligible for cleanup.\n",
        candidates.len()
    ));
    #[cfg(feature = "gui")]
    if let CleanupMode::Reviewed(preview) = &mode {
        ensure!(
            preview == &report,
            "Cleanup candidates changed. Preview cleanup again."
        );
    }
    if !matches!(mode, CleanupMode::Preview) && !candidates.is_empty() {
        let bytes = download_metadata(backend, link, CURRENT_RELEASE_PATH, 64 * 1024).await?;
        let record: SignedRelease = serde_json::from_slice(&bytes)?;
        ensure!(
            record.verify_with_hex_key(public_key, &current.pack_id, Some(current))? == *current,
            "the current release changed; preview cleanup again"
        );
        backend.trash_public_files(root, link, &candidates).await?;
        report.push_str(&format!("Moved {} payloads to Trash.\n", candidates.len()));
    }
    Ok(report)
}
