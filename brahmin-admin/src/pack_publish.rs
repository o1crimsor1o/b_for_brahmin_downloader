//! Pack publishing, rollback, and cleanup.
//!
//! A release is published in this order:
//!
//! 1. [`prepare_review`] compares the draft with the live release.
//! 2. New payloads are uploaded under their SHA-256 and read back.
//! 3. The manifest is uploaded under its SHA-256 and read back.
//! 4. The signed `current.json` record is replaced. This step alone makes the release live.
//!
//! Installers refuse a record with a lower publication number than one they have seen, so numbers
//! only go up. A rollback is therefore a new publication of old content.
//!
//! A [`Journal`] beside the signing seed records each publication, and is written before the live
//! record is replaced. If the reply to that upload is lost, the next run can tell whether it
//! arrived.
//!
//! After a publish, the CLI and the GUI rebuild the pack's Windows installer. A failed build does not
//! affect the release.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    future::Future,
    io,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    backend::{ConflictStrategy, ProtonBackend, RemoteEntry},
    integrity::{HashingWriter, hash_reader},
    pack::{PackFile, PackManifest, plan_payloads},
    release::{CURRENT_RELEASE_PATH, CurrentRelease, ReleaseState, SignedRelease},
    share_settings::ShareAccess,
};
use serde::{Deserialize, Serialize};

use crate::{drive::CliBackend, pack_artifacts, pack_manifest, snapshot::VerifiedSnapshot, store};

/// A pack update waiting for approval.
#[derive(Serialize, Deserialize)]
pub struct PublishReview {
    /// Manifest of the draft as hashed for the review.
    pub(crate) manifest: PackManifest,
    /// What publishing it would change.
    pub(crate) changes: ReviewChanges,
}

/// The difference between a draft and the live release.
#[derive(Serialize, Deserialize)]
pub(crate) struct ReviewChanges {
    /// Live release the review was made against. Publishing is refused if it changed.
    previous: Option<CurrentRelease>,
    /// One file per payload that has to be uploaded.
    pub(crate) uploads: Vec<PackFile>,
    /// One file per payload that is already on Drive and verified.
    pub(crate) reused: Vec<PackFile>,
    /// Files of the live release whose install paths are gone.
    pub(crate) removed: Vec<PackFile>,
    /// Total size of the uploads, in bytes.
    pub(crate) upload_bytes: u64,
    /// Free local space needed while uploading, in bytes.
    pub(crate) staging_bytes: u64,
    /// Whether the files are the same and only other details changed.
    metadata_only: bool,
    /// Whether the live release already matches.
    pub(crate) no_changes: bool,
}

/// A progress update for the GUI.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub(crate) struct PublishProgress {
    /// What is happening now.
    pub message: String,
    /// Upload totals, once uploading has started.
    pub payloads: Option<PayloadProgress>,
}

impl PublishProgress {
    /// Creates an update without upload totals.
    pub(crate) fn stage(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            payloads: None,
        }
    }

    /// Creates an update with upload totals.
    fn upload(message: String, payloads: PayloadProgress) -> Self {
        Self {
            message,
            payloads: Some(payloads),
        }
    }
}

/// Upload totals.
#[derive(Clone, Copy)]
pub(crate) struct PayloadProgress {
    /// Payloads uploaded so far.
    pub uploaded: usize,
    /// Payloads to upload.
    pub total_files: usize,
    /// Bytes uploaded so far. Counts whole payloads only.
    pub bytes_uploaded: u64,
    /// Bytes to upload.
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub total_bytes: u64,
    /// Time spent uploading finished payloads. Leaves out preparing and verifying files.
    pub upload_time: Duration,
}

impl PayloadProgress {
    /// Adds a finished payload to the totals.
    fn uploaded(&mut self, bytes: u64, elapsed: Duration) {
        self.uploaded += 1;
        self.bytes_uploaded += bytes;
        self.upload_time += elapsed;
    }

    /// Returns the average speed of all finished uploads, or `None` before there is one to measure.
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub fn average_bytes_per_second(&self) -> Option<u64> {
        (self.bytes_uploaded > 0 && !self.upload_time.is_zero())
            .then(|| (self.bytes_uploaded as f64 / self.upload_time.as_secs_f64()) as u64)
    }
}

/// Error for a publish that was aborted before it went live.
#[derive(Debug)]
pub(crate) struct PublishAborted;

impl std::fmt::Display for PublishAborted {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Publish aborted before promotion. Preview the pack again to retry.")
    }
}

impl std::error::Error for PublishAborted {}

/// Lets the GUI abort a publish that runs on another thread.
#[derive(Default)]
pub(crate) struct PublishControl {
    /// One of [`UPLOADING`], [`ABORT_REQUESTED`], or [`FINALIZING`].
    state: AtomicU8,
    /// Wakes the publish when an abort is requested.
    signal: tokio::sync::Notify,
}

/// Nothing is live yet, so the publish can still be aborted.
const UPLOADING: u8 = 0;
/// An abort was requested and the publish is stopping.
const ABORT_REQUESTED: u8 = 1;
/// The release is going live and can no longer be aborted.
const FINALIZING: u8 = 2;

impl PublishControl {
    /// Returns whether an abort would still have an effect.
    #[cfg(feature = "gui")]
    pub(crate) fn can_abort(&self) -> bool {
        self.state.load(Ordering::Relaxed) == UPLOADING
    }

    /// Returns whether an abort was requested.
    #[cfg(feature = "gui")]
    pub(crate) fn abort_requested(&self) -> bool {
        self.state.load(Ordering::Relaxed) == ABORT_REQUESTED
    }

    /// Requests an abort. Does nothing once the release is going live.
    #[cfg(any(feature = "gui", test))]
    pub(crate) fn request_abort(&self) {
        if self
            .state
            .compare_exchange(
                UPLOADING,
                ABORT_REQUESTED,
                Ordering::Relaxed,
                Ordering::Relaxed,
            )
            .is_ok()
        {
            self.signal.notify_one();
        }
    }

    /// Stops here if an abort was requested.
    ///
    /// # Errors
    ///
    /// Returns [`PublishAborted`] after an abort request.
    fn checkpoint(&self) -> Result<()> {
        if self.state.load(Ordering::Relaxed) == ABORT_REQUESTED {
            return Err(PublishAborted.into());
        }
        Ok(())
    }

    /// Ends the part of a publish that can be aborted.
    ///
    /// Once promotion starts, its outcome is recorded even if the GUI requests an abort.
    ///
    /// # Errors
    ///
    /// Returns [`PublishAborted`] when an abort was requested first.
    fn begin_finalizing(&self) -> Result<()> {
        self.state
            .compare_exchange(UPLOADING, FINALIZING, Ordering::Relaxed, Ordering::Relaxed)
            .map(|_| ())
            .map_err(|_| PublishAborted.into())
    }

    /// Runs an operation and drops it if an abort is requested.
    ///
    /// # Errors
    ///
    /// Returns [`PublishAborted`] after an abort request, or the operation's error.
    async fn while_uploading<T>(&self, operation: impl Future<Output = Result<T>>) -> Result<T> {
        self.checkpoint()?;
        tokio::select! {
            biased;
            _ = self.signal.notified() => Err(PublishAborted.into()),
            result = operation => result,
        }
    }
}

/// Hashes a draft's files, reporting progress and calling `check` before each one.
///
/// # Errors
///
/// Fails when a file cannot be hashed, the manifest is invalid, or `check` returns an error.
fn hash_pack(
    draft: &Path,
    progress: &mut dyn FnMut(PublishProgress),
    mut check: impl FnMut() -> Result<()>,
) -> Result<(PackManifest, pack_manifest::Draft)> {
    let hashed = pack_manifest::build(draft, |index, total, destination| {
        check()?;
        progress(PublishProgress::stage(format!(
            "Checking local file {index}/{total} · {destination}"
        )));
        Ok(())
    })?;
    check()?;
    Ok(hashed)
}

/// A review file given to `pack-publish`.
#[derive(Deserialize)]
#[serde(untagged)]
enum Reviewed {
    /// Full output of `pack-review`, including the changes that were approved.
    Incremental(Box<PublishReview>),
    /// Only a manifest, as `pack-manifest` prints it. The changes were not reviewed, so they are
    /// not compared.
    Manifest(PackManifest),
}

impl Reviewed {
    /// Returns the approved manifest.
    fn manifest(&self) -> &PackManifest {
        match self {
            Self::Incremental(review) => &review.manifest,
            Self::Manifest(manifest) => manifest,
        }
    }
}

/// The pack's current state on Drive.
struct RemotePack {
    /// Pinned path of the pack folder.
    root: String,
    /// Every file in the share, by path.
    listing: BTreeMap<String, RemoteEntry>,
    /// Verified live record, or `None` before the first release.
    current: Option<CurrentRelease>,
    /// Manifest of the live release. `None` when it is unavailable or its manifest is gone.
    prior: Option<PackManifest>,
}

impl RemotePack {
    /// Verifies the share and reads its live release.
    ///
    /// # Errors
    ///
    /// Fails when the folder and Viewer link do not match, or the record or manifest is too large,
    /// invalid, or not signed for this pack.
    async fn read(
        backend: &mut CliBackend,
        root: &str,
        link: &str,
        public_key: &str,
        pack: &str,
    ) -> Result<Self> {
        let root = backend.verify_publish_destination(root, link).await?;
        let entries = backend.list_shared_folder(link).await?;
        let current = if entries
            .iter()
            .any(|entry| entry.path == CURRENT_RELEASE_PATH)
        {
            let bytes = download_metadata(backend, link, CURRENT_RELEASE_PATH, 64 * 1024).await?;
            let record: SignedRelease = serde_json::from_slice(&bytes)?;
            Some(record.verify_with_hex_key(public_key, pack, None)?)
        } else {
            None
        };
        let prior = if let Some(CurrentRelease {
            state:
                ReleaseState::Available {
                    manifest_path,
                    manifest_sha256,
                    ..
                },
            ..
        }) = &current
            && entries.iter().any(|entry| entry.path == *manifest_path)
        {
            let bytes = download_metadata(backend, link, manifest_path, 16 * 1024 * 1024).await?;
            let (actual, _) = hash_reader(bytes.as_slice())?;
            ensure!(
                actual == *manifest_sha256,
                "current pack manifest hash mismatch"
            );
            let manifest: PackManifest = serde_json::from_slice(&bytes)?;
            manifest.validate()?;
            ensure!(
                manifest.pack_id == pack,
                "current manifest is for a different pack"
            );
            Some(manifest)
        } else {
            None
        };
        let listing = entries
            .into_iter()
            .map(|entry| (entry.path.clone(), entry))
            .collect();
        Ok(Self {
            root,
            listing,
            current,
            prior,
        })
    }

    /// Reuses the live version label when only the label differs, so that an unchanged pack is not
    /// published again.
    fn normalized(&self, mut manifest: PackManifest) -> PackManifest {
        if let Some(prior) = &self.prior
            && prior.files == manifest.files
            && prior.archives == manifest.archives
            && prior.nsfw_mods == manifest.nsfw_mods
            && prior.mod_files == manifest.mod_files
        {
            manifest.version.clone_from(&prior.version);
        }
        manifest
    }

    /// Works out what publishing a manifest would change.
    ///
    /// A payload already on Drive is downloaded and hashed, unless the live release lists it with
    /// the same size.
    ///
    /// # Errors
    ///
    /// Fails when a payload cannot be checked or the files are inconsistent.
    async fn changes(
        &self,
        backend: &impl ProtonBackend,
        link: &str,
        manifest: &PackManifest,
        state: &ReleaseState,
    ) -> Result<ReviewChanges> {
        let previously_verified: BTreeSet<_> = self
            .prior
            .iter()
            .flat_map(|prior| &prior.files)
            .map(|file| (&file.sha256, file.size_bytes))
            .collect();
        let mut checked = BTreeSet::new();
        let mut reusable = BTreeSet::new();
        let mut verified_sizes = BTreeMap::new();
        for file in &manifest.files {
            let path = file.payload_path();
            if checked.insert(&file.sha256)
                && let Some(entry) = self.listing.get(&path)
                && ((entry.plaintext_size == Some(file.size_bytes)
                    && previously_verified.contains(&(&file.sha256, file.size_bytes)))
                    || payload_matches(backend, link, file, &entry.uid).await?)
            {
                reusable.insert(file.sha256.clone());
                verified_sizes.insert(path, file.size_bytes);
            }
        }
        let payloads = plan_payloads(&manifest.files, &reusable, &verified_sizes)?;
        let destinations: BTreeSet<_> = manifest
            .files
            .iter()
            .map(|file| (file.root, file.destination.to_uppercase()))
            .collect();
        let removed = self
            .prior
            .iter()
            .flat_map(|prior| &prior.files)
            .filter(|file| !destinations.contains(&(file.root, file.destination.to_uppercase())))
            .cloned()
            .collect();
        let unchanged = self
            .current
            .as_ref()
            .is_some_and(|record| record.state == *state);
        Ok(ReviewChanges {
            previous: self.current.clone(),
            staging_bytes: staging_space(&payloads.upload, &manifest.files),
            upload_bytes: payloads.upload_bytes,
            no_changes: unchanged && self.prior.is_some() && payloads.upload.is_empty(),
            metadata_only: !unchanged
                && self
                    .prior
                    .as_ref()
                    .is_some_and(|prior| prior.files == manifest.files),
            uploads: payloads.upload.into_iter().cloned().collect(),
            reused: payloads.reuse.into_iter().cloned().collect(),
            removed,
        })
    }
}

/// Prints a review as JSON for the CLI.
///
/// # Errors
///
/// Fails for the same reasons as [`prepare_review`].
pub async fn review(draft_path: &Path, seed_file: &Path, root: &str) -> Result<()> {
    let access = ShareAccess::from_env();
    let review = prepare_review(draft_path, seed_file, root, &access, &mut |_| {}).await?;
    serde_json::to_writer(io::stdout().lock(), &review)?;
    println!();
    Ok(())
}

/// Hashes a draft and compares it with the live release. Writes nothing to Drive.
///
/// # Errors
///
/// Fails when the draft, seed, or Viewer link is invalid, a source file cannot be read, the live
/// release cannot be verified, or there is too little free space for staging.
pub(crate) async fn prepare_review(
    draft_path: &Path,
    seed_file: &Path,
    root: &str,
    access: &ShareAccess,
    progress: &mut dyn FnMut(PublishProgress),
) -> Result<PublishReview> {
    let _lock = store::lock_catalog(seed_file)?;
    access.validate("Set BRAHMIN_SHARE_URL to the pack's Viewer link.")?;
    let (manifest, _) = hash_pack(draft_path, progress, || Ok(()))?;
    let seed = crate::read_pack_seed(seed_file)?;
    let public_key = SignedRelease::public_key_for_seed(&seed);
    drop(seed);
    let mut backend = CliBackend::new(access.password());
    let link = &access.link;
    progress(PublishProgress::stage(
        "Checking the current release on Proton Drive…",
    ));
    let remote = RemotePack::read(&mut backend, root, link, &public_key, &manifest.pack_id).await?;
    let normalized = remote.normalized(manifest.clone());
    let (state, _) = release_state(&normalized)?;
    progress(PublishProgress::stage(
        "Checking which payloads can be reused…",
    ));
    let changes = remote.changes(&backend, link, &normalized, &state).await?;
    check_staging_space(changes.staging_bytes)?;
    Ok(PublishReview { manifest, changes })
}

/// Publishes a reviewed draft from the CLI, then rebuilds the pack's Windows installer.
///
/// # Errors
///
/// Fails when the review cannot be read, or for the same reasons as [`publish`].
pub async fn run(
    draft_path: &Path,
    reviewed_path: &Path,
    seed_file: &Path,
    root: &str,
) -> Result<()> {
    let access = ShareAccess::from_env();
    let reviewed: Reviewed = store::read_json(reviewed_path)?;
    let pack = reviewed.manifest().pack_id.clone();
    let message = publish(
        draft_path,
        reviewed,
        seed_file,
        root,
        &access,
        &mut |_| {},
        &PublishControl::default(),
    )
    .await?;
    // Printed before the build, which can take minutes, so the result is known if it is interrupted.
    println!("{message}");
    println!(
        "{}",
        pack_artifacts::after_publish(None, &pack, seed_file, &access)
    );
    Ok(())
}

/// Publishes a reviewed draft from the GUI and returns a message about the result.
///
/// # Errors
///
/// Fails for the same reasons as [`publish`].
#[cfg(feature = "gui")]
pub(crate) async fn publish_review(
    draft_path: &Path,
    review: PublishReview,
    seed_file: &Path,
    root: &str,
    access: &ShareAccess,
    progress: &mut dyn FnMut(PublishProgress),
    control: &PublishControl,
) -> Result<String> {
    publish(
        draft_path,
        Reviewed::Incremental(Box::new(review)),
        seed_file,
        root,
        access,
        progress,
        control,
    )
    .await
}

/// Publishes a reviewed draft and returns a message about the result.
///
/// Each payload is uploaded while the next one is staged and the previous one is verified. At most
/// two staged copies exist at once.
///
/// # Errors
///
/// Fails when the draft or live release changed since the review, an earlier release is still
/// unresolved, an upload or its verification fails, the publish is aborted, or the new record does
/// not appear. After a failure while going live, retrying the same draft settles the outcome.
async fn publish(
    draft_path: &Path,
    reviewed: Reviewed,
    seed_file: &Path,
    root: &str,
    access: &ShareAccess,
    progress: &mut dyn FnMut(PublishProgress),
    control: &PublishControl,
) -> Result<String> {
    control.checkpoint()?;
    let _lock = store::lock_catalog(seed_file)?;
    access.validate("Set the pack's Viewer link in Publisher settings.")?;
    let draft = pack_manifest::Draft::read(draft_path)?;
    let approved = reviewed.manifest();
    let approved_changes = match &reviewed {
        Reviewed::Incremental(review) => Some(&review.changes),
        Reviewed::Manifest(_) => None,
    };
    approved.validate()?;
    let seed = crate::read_pack_seed(seed_file)?;
    let public_key = SignedRelease::public_key_for_seed(&seed);
    let mut backend = CliBackend::new(access.password());
    let link = &access.link;
    let requested_root = root;
    progress(PublishProgress::stage(
        "Checking the current release on Proton Drive…",
    ));
    let remote = control
        .while_uploading(RemotePack::read(
            &mut backend,
            root,
            link,
            &public_key,
            &approved.pack_id,
        ))
        .await?;
    let root = &remote.root;
    let previous = &remote.current;
    let journal_path = journal_path(seed_file, root, &approved.pack_id)?;
    let mut journal = load_journal(&journal_path)?;
    journal.observe(previous.as_ref())?;
    store::write_json(&journal_path, &journal, true)?;
    let manifest = remote.normalized(approved.clone());
    let (state, manifest_bytes) = release_state(&manifest)?;
    let ReleaseState::Available {
        manifest_path,
        manifest_sha256,
        ..
    } = &state
    else {
        unreachable!("a pack manifest is available");
    };
    progress(PublishProgress::stage(
        "Checking which payloads can be reused…",
    ));
    let changes = control
        .while_uploading(remote.changes(&backend, link, &manifest, &state))
        .await?;
    if let Some(approved) = approved_changes {
        ensure!(
            changes.no_changes
                || (approved.previous == changes.previous
                    && changes
                        .uploads
                        .iter()
                        .all(|file| approved.uploads.contains(file))
                    && approved.removed == changes.removed),
            "The remote publish plan changed. Review the draft again before publishing."
        );
    }
    let mut uploads: BTreeSet<_> = changes.uploads.iter().map(|file| &file.sha256).collect();
    let mut unchecked_uploads = uploads.clone();
    let checked = draft.manifest(draft_path, |number, total, destination, source| {
        control.checkpoint()?;
        // The first source of each new payload is hashed while staging its upload.
        // Other entries still need checking, even when they share a payload.
        if let Some(file) = approved.files.get(number - 1)
            && unchecked_uploads.remove(&file.sha256)
        {
            return Ok((file.sha256.clone(), file.size_bytes));
        }
        progress(PublishProgress::stage(format!(
            "Checking local file {number}/{total} · {destination}"
        )));
        pack_manifest::hash_source(source)
    })?;
    ensure!(
        checked == *approved,
        "pack files changed since review; generate and review the manifest again"
    );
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
        state: state.clone(),
    };
    if let Some(pending) = &journal.pending {
        ensure!(
            pending.intended == release,
            "an earlier promotion is pending; retry the same draft"
        );
    }
    let signed = SignedRelease::sign_with_seed(&release, &seed);
    drop(seed);
    let signed = signed?;
    check_staging_space(changes.staging_bytes)?;
    let mut transfer = PayloadProgress {
        uploaded: 0,
        total_files: changes.uploads.len(),
        bytes_uploaded: 0,
        total_bytes: changes.upload_bytes,
        upload_time: Duration::ZERO,
    };
    // Draft sources are relative to the draft file.
    let parent = draft_path.parent().unwrap_or(Path::new("."));
    let mut pending_verification = None;
    let payload_dir = format!("{root}/pack/payloads");
    let mut sources = manifest
        .files
        .iter()
        .zip(draft.files)
        .filter(|(file, _)| uploads.remove(&file.sha256))
        .peekable();
    let mut staged = None;
    while let Some((file, source)) = sources.next() {
        control.checkpoint()?;
        let file_number = transfer.uploaded + 1;
        let snapshot = match staged.take() {
            Some(snapshot) => snapshot,
            None => {
                progress(PublishProgress::upload(
                    format!(
                        "Preparing payload {file_number}/{} · {}",
                        transfer.total_files, file.destination
                    ),
                    transfer,
                ));
                stage_payload(control, file, parent.join(source.source), async { Ok(()) })
                    .await?
                    .1
            }
        };
        let message = if pending_verification.is_some() {
            format!(
                "Uploading payload {file_number}/{} · {} (verifying previous payload)",
                transfer.total_files, file.destination
            )
        } else {
            format!(
                "Uploading payload {file_number}/{} · {}",
                transfer.total_files, file.destination
            )
        };
        progress(PublishProgress::upload(message, transfer));
        let transfer_payload = async {
            let upload = async {
                let started = Instant::now();
                let uid = backend
                    .upload_public_file(&snapshot.path, &payload_dir)
                    .await?
                    .uid;
                Ok((uid, started.elapsed()))
            };
            let (receipt, ()) = tokio::try_join!(
                upload,
                verify_payload(&backend, link, pending_verification.take()),
            )?;
            Ok(receipt)
        };
        let (uid, elapsed) = if let Some((next_file, source)) = sources.peek() {
            let (receipt, next_snapshot) = stage_payload(
                control,
                next_file,
                parent.join(&source.source),
                transfer_payload,
            )
            .await?;
            staged = Some(next_snapshot);
            receipt
        } else {
            control.while_uploading(transfer_payload).await?
        };
        transfer.uploaded(file.size_bytes, elapsed);
        pending_verification = Some((file, uid));
    }
    if pending_verification.is_some() {
        progress(PublishProgress::upload(
            "Verifying the final payload on Proton Drive…".into(),
            transfer,
        ));
        control
            .while_uploading(verify_payload(&backend, link, pending_verification))
            .await?;
    }
    progress(PublishProgress::upload(
        "Checking the release manifest on Proton Drive…".into(),
        transfer,
    ));
    if (!unchanged || remote.prior.is_none())
        && (!remote.listing.contains_key(manifest_path)
            || !control
                .while_uploading(remote_matches(
                    &backend,
                    link,
                    manifest_path,
                    manifest_sha256,
                ))
                .await?)
    {
        progress(PublishProgress::upload(
            "Uploading the release manifest…".into(),
            transfer,
        ));
        control
            .while_uploading(upload_metadata(
                &backend,
                root,
                manifest_path,
                &manifest_bytes,
            ))
            .await?;
        ensure!(
            control
                .while_uploading(remote_matches(
                    &backend,
                    link,
                    manifest_path,
                    manifest_sha256
                ))
                .await?,
            "manifest verification failed"
        );
    }
    control.begin_finalizing()?;
    if unchanged {
        progress(PublishProgress::stage("Finishing publication checks…"));
        let message = format!("Publication {publication} is already current.");
        return Ok(release_report(
            message,
            seed_file,
            &manifest.pack_id,
            requested_root,
            access,
        ));
    }
    journal.pending = Some(Pending {
        expected: previous.clone(),
        intended: release.clone(),
    });
    store::write_json(&journal_path, &journal, true)?;
    progress(PublishProgress::upload(
        "Making the release available to installers…".into(),
        transfer,
    ));
    promote(
        &backend,
        root,
        link,
        &public_key,
        &release,
        previous.as_ref(),
        &signed,
    )
    .await?;
    journal.observe(Some(&release))?;
    store::write_json(&journal_path, &journal, true)?;
    progress(PublishProgress::stage(
        "Saving release history and recovery information…",
    ));
    let message = format!(
        "Published pack {} as publication {}.",
        manifest.version, release.publication
    );
    Ok(release_report(
        message,
        seed_file,
        &manifest.pack_id,
        requested_root,
        access,
    ))
}

/// Checks that the live release can be installed with this key and Viewer link. Called before an
/// installer is built for them.
///
/// # Errors
///
/// Fails when there is no installable release, the pack, key, or manifest does not match, or the
/// check takes more than a minute.
pub(crate) async fn verify_live_pack(pack: &str, key: &str, access: &ShareAccess) -> Result<()> {
    access.validate("Set the published pack’s Viewer link in Publisher Settings.")?;
    let backend =
        brahmin_core::backend::PublicLinkBackend::new(access.password()).with_session_reuse();
    tokio::time::timeout(Duration::from_secs(60), async {
        let record = download_metadata(&backend, &access.link, CURRENT_RELEASE_PATH, 64 * 1024)
            .await
            .context("opening the live release record in Proton Drive")?;
        let record: SignedRelease = serde_json::from_slice(&record)?;
        let release = record
            .verify_with_hex_key(key, pack, None)
            .context("the Viewer link, pack ID, or signing seed does not match the live pack")?;
        let ReleaseState::Available {
            manifest_path,
            manifest_sha256,
            version,
            ..
        } = release.state
        else {
            anyhow::bail!("Publish the pack before building its Windows installer");
        };
        let bytes = download_metadata(&backend, &access.link, &manifest_path, 16 * 1024 * 1024)
            .await
            .context("opening the live pack manifest in Proton Drive")?;
        ensure!(
            hash_reader(bytes.as_slice())?.0 == manifest_sha256,
            "live manifest hash mismatch"
        );
        let manifest: PackManifest = serde_json::from_slice(&bytes)?;
        manifest.validate()?;
        ensure!(
            manifest.pack_id == pack && manifest.version == version,
            "the live manifest belongs to a different release"
        );
        Ok(())
    })
    .await
    .context("Proton Drive timed out while checking the live pack")?
}

/// Runs the automatic recovery backup and adds its result to a message.
fn release_report(
    message: String,
    seed_file: &Path,
    pack_id: &str,
    root: &str,
    access: &ShareAccess,
) -> String {
    match crate::pack_recovery::after_release(seed_file, pack_id, root, access) {
        Some(backup) => format!("{backup}\n{message}"),
        None => message,
    }
}

/// Returns the free space needed for staging: the largest pair of payloads that are staged one
/// after the other.
fn staging_space(uploads: &[&PackFile], files: &[PackFile]) -> u64 {
    let mut hashes: BTreeSet<_> = uploads.iter().map(|file| &file.sha256).collect();
    let mut previous = 0_u64;
    let mut required = 0;
    for file in files.iter().filter(|file| hashes.remove(&file.sha256)) {
        required = required.max(previous.saturating_add(file.size_bytes));
        previous = file.size_bytes;
    }
    required
}

/// Makes a verified copy of a source file while `operation` runs, and returns both results.
///
/// # Errors
///
/// Fails when the publish is aborted, the file changed, or the operation fails.
async fn stage_payload<T>(
    control: &PublishControl,
    file: &PackFile,
    source: std::path::PathBuf,
    operation: impl Future<Output = Result<T>>,
) -> Result<(T, VerifiedSnapshot)> {
    let cancelled = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&cancelled);
    let hash = file.sha256.clone();
    let size = file.size_bytes;
    let mut preparation = tokio::task::spawn_blocking(move || {
        VerifiedSnapshot::create_named_checked(&source, hash.as_ref(), &hash, size, || {
            if stop.load(Ordering::Relaxed) {
                return Err(io::Error::other("payload staging stopped"));
            }
            Ok(())
        })
    });
    let mut preparation_finished = false;
    let result = control
        .while_uploading(async {
            tokio::try_join!(operation, async {
                let snapshot = (&mut preparation).await;
                preparation_finished = true;
                snapshot?
            })
        })
        .await;
    if !preparation_finished {
        cancelled.store(true, Ordering::Relaxed);
        // Wait for the worker to release its temporary file before releasing the publish lock.
        let _ = preparation.await;
    }
    result
}

/// Checks that the staging folder has enough free space.
///
/// # Errors
///
/// Fails when it has less than `required` bytes.
fn check_staging_space(required: u64) -> Result<()> {
    if required > 0 {
        let staging = store::upload_staging()?;
        let available = fs2::available_space(staging.path())?;
        ensure!(
            available >= required,
            "Pack staging needs {} free. Free another {} and try again.",
            brahmin_core::size::format_bytes(required),
            brahmin_core::size::format_bytes(required.saturating_sub(available))
        );
    }
    Ok(())
}

/// Builds the release state and the exact manifest bytes it refers to. The minimum installer
/// version is the oldest one that understands the manifest.
///
/// # Errors
///
/// Fails when the manifest cannot be serialized.
fn release_state(manifest: &PackManifest) -> Result<(ReleaseState, Vec<u8>)> {
    let manifest_bytes = serde_json::to_vec(manifest)?;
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
    Ok((state, manifest_bytes))
}

/// Local record of a pack's publications, saved beside the signing seed.
///
/// It is the publisher's protection against a rolled-back or replaced `current.json`.
#[derive(Default, Serialize, Deserialize)]
struct Journal {
    /// Every publication seen, oldest first.
    history: Vec<CurrentRelease>,
    /// When each publication stopped being kept, in seconds since the Unix epoch.
    #[serde(default)]
    unretained: BTreeMap<u64, u64>,
    /// A publication whose outcome is not known yet.
    pending: Option<Pending>,
}

/// A publication that was about to go live.
#[derive(Serialize, Deserialize)]
struct Pending {
    /// Live record it was going to replace.
    expected: Option<CurrentRelease>,
    /// The new record.
    intended: CurrentRelease,
}

impl Journal {
    /// Updates the history with the live record and settles a pending publication.
    ///
    /// # Errors
    ///
    /// Fails when the live record is missing, older than the history, or neither the pending one
    /// nor the one it replaces.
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

/// Returns the history file of one pack in one Drive folder. Its name is the seed's path plus a
/// hash of the folder and pack ID.
///
/// # Errors
///
/// Fails when hashing fails.
fn journal_path(seed: &Path, share: &str, pack: &str) -> Result<std::path::PathBuf> {
    let mut name = seed.as_os_str().to_os_string();
    let (hash, _) = hash_reader(format!("{share}\n{pack}").as_bytes())?;
    name.push(format!(".{hash}.release-history.json"));
    Ok(name.into())
}

/// Reads the history, or returns an empty one when the file does not exist.
///
/// # Errors
///
/// Fails when the file cannot be read or is malformed.
fn load_journal(path: &Path) -> Result<Journal> {
    match fs::File::open(path) {
        Ok(file) => Ok(serde_json::from_reader(file).context("reading pack release history")?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Journal::default()),
        Err(error) => Err(error.into()),
    }
}

/// Replaces the live record and confirms the result through the Viewer link.
///
/// # Errors
///
/// Fails when the new record does not appear or another one did. Retrying the same release settles
/// the outcome.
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

/// Verifies an uploaded payload. Does nothing for `None`.
///
/// # Errors
///
/// Fails when the payload cannot be downloaded or differs.
async fn verify_payload(
    backend: &impl ProtonBackend,
    link: &str,
    payload: Option<(&PackFile, String)>,
) -> Result<()> {
    if let Some((file, uid)) = payload {
        ensure!(
            payload_matches(backend, link, file, &uid).await?,
            "payload verification failed: {}",
            file.payload_path()
        );
    }
    Ok(())
}

/// Returns whether the payload with this ID has the expected contents.
///
/// # Errors
///
/// Fails when it cannot be downloaded.
async fn payload_matches(
    backend: &impl ProtonBackend,
    link: &str,
    file: &PackFile,
    uid: &str,
) -> Result<bool> {
    let mut writer = HashingWriter::new(io::sink());
    backend
        .download_pack_payload(link, &file.payload_path(), uid, &mut writer)
        .await?;
    Ok(writer.finish() == file.sha256)
}

/// Returns whether a file in the share has the expected SHA-256.
///
/// # Errors
///
/// Fails when it cannot be downloaded.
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

/// Downloads a small file into memory, up to `remaining` bytes.
///
/// # Errors
///
/// Fails when the download fails or the file is larger.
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

/// Uploads a small file to `path` in the share, replacing any existing one.
///
/// # Errors
///
/// Fails when the upload fails.
///
/// # Panics
///
/// Panics when `path` has no folder. Every pack metadata path has one.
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

/// What to do with a pack's releases.
pub enum ReleaseAction {
    /// List them.
    History,
    /// Make the pack unavailable to installers.
    Retire,
    /// Republish the content of an earlier publication.
    Rollback(u64),
    /// Stop keeping a publication, so its files can be cleaned up later.
    Forget(u64),
    /// Find or trash payloads that no kept publication uses.
    Cleanup(CleanupMode),
}

/// How far a cleanup goes.
pub enum CleanupMode {
    /// Only list the payloads.
    Preview,
    /// Move them to Trash.
    Trash,
    /// Move them to Trash if the list still equals this reviewed report.
    #[cfg(feature = "gui")]
    Reviewed(String),
}

/// Runs a release action and writes its report to `output`.
///
/// # Errors
///
/// Fails when the live release cannot be verified, an earlier release is unresolved, the
/// publication is unknown or no longer kept, its files are damaged, or an upload fails.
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
    let seed = crate::read_pack_seed(seed_file)?;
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
            if let Some(message) =
                crate::pack_recovery::after_release(seed_file, pack, requested_root, access)
            {
                writeln!(output, "{message}")?;
            }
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
        let message = if current.state == ReleaseState::Unavailable {
            "Live production is already clear"
        } else {
            "Already current"
        };
        writeln!(output, "{message} at publication {}.", current.publication)?;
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
    drop(seed);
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
    if let Some(message) =
        crate::pack_recovery::after_release(seed_file, pack, requested_root, access)
    {
        writeln!(output, "{message}")?;
    }
    let message = if intended.state == ReleaseState::Unavailable {
        "Cleared live production"
    } else {
        "Published release state"
    };
    writeln!(output, "{message} as publication {}.", intended.publication)?;
    Ok(())
}

/// Returns the current time in seconds since the Unix epoch.
///
/// # Errors
///
/// Fails when the clock is set before 1970.
fn epoch_seconds() -> Result<u64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs())
}

/// Finds payloads used only by publications that stopped being kept at least seven days ago, and
/// trashes them if `mode` says so. Returns a report.
///
/// The delay gives installers that are still downloading an older release time to finish. Manifests
/// are always kept.
///
/// # Errors
///
/// Fails when the history has gaps, a manifest cannot be verified, or the live release or reviewed
/// list changed.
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

    // Each payload maps to its size and to the latest time a release using it stopped being kept.
    // None means it is still in use.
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Staging needs room for two consecutive uploads, and reused or repeated payloads need none.
    #[test]
    fn staging_space_counts_adjacent_distinct_uploads_only() {
        let make_file = |digit: char, size_bytes| PackFile {
            root: brahmin_core::pack::InstallRoot::Game,
            destination: format!("{digit}.ba2"),
            sha256: digit.to_string().repeat(64),
            size_bytes,
        };
        let first = make_file('a', 100);
        let second = make_file('b', 10);
        let reused = make_file('c', 500);
        let last = make_file('d', 90);
        let files = [
            first.clone(),
            reused,
            first.clone(),
            second.clone(),
            last.clone(),
        ];
        assert_eq!(staging_space(&[&first, &second, &last], &files), 110);
        assert_eq!(staging_space(&[&first], &files), 100);
        assert_eq!(staging_space(&[], &files), 0);
    }

    /// A staged copy and the operation beside it both finish.
    #[tokio::test]
    async fn staging_and_transfer_finish_together() -> Result<()> {
        let root = tempfile::tempdir()?;
        let source = root.path().join("source");
        fs::write(&source, b"payload")?;
        let (sha256, size_bytes) = hash_reader(&b"payload"[..])?;
        let file = PackFile {
            root: brahmin_core::pack::InstallRoot::Game,
            destination: "data.ba2".into(),
            sha256,
            size_bytes,
        };
        let control = PublishControl::default();
        let (uploaded, snapshot) = stage_payload(&control, &file, source, async {
            tokio::task::yield_now().await;
            Ok(42)
        })
        .await?;
        assert_eq!(uploaded, 42);
        assert_eq!(fs::read(snapshot.path)?, b"payload");
        Ok(())
    }

    /// An abort stops a stuck upload, and the release can no longer go live.
    #[tokio::test]
    async fn abort_stops_an_in_flight_upload_before_finalizing() -> Result<()> {
        let control = PublishControl::default();
        let result = control
            .while_uploading(async {
                control.request_abort();
                std::future::pending::<Result<()>>().await
            })
            .await;
        assert!(result.unwrap_err().is::<PublishAborted>());
        assert!(
            control
                .begin_finalizing()
                .unwrap_err()
                .is::<PublishAborted>()
        );
        Ok(())
    }

    /// An abort after the release starts going live is ignored.
    #[test]
    fn abort_does_not_interrupt_finalizing_the_release() -> Result<()> {
        let control = PublishControl::default();
        control.begin_finalizing()?;
        control.request_abort();
        assert_eq!(control.state.load(Ordering::Relaxed), FINALIZING);
        Ok(())
    }

    /// Totals count whole payloads, and speed is averaged over all of them.
    #[test]
    fn payload_progress_counts_completed_bytes_and_averages_all_uploads() {
        let mut progress = PayloadProgress {
            uploaded: 0,
            total_files: 2,
            bytes_uploaded: 0,
            total_bytes: 180,
            upload_time: Duration::ZERO,
        };
        assert_eq!(progress.average_bytes_per_second(), None);
        progress.uploaded(120, Duration::from_secs(2));
        assert_eq!(progress.uploaded, 1);
        assert_eq!(progress.bytes_uploaded, 120);
        assert_eq!(progress.average_bytes_per_second(), Some(60));
        progress.uploaded(60, Duration::from_secs(3));
        assert_eq!(progress.uploaded, progress.total_files);
        assert_eq!(progress.bytes_uploaded, progress.total_bytes);
        assert_eq!(progress.average_bytes_per_second(), Some(36));
    }

    use brahmin_core::backend::{RateLimiter, RemoteEntry};
    use std::{cell::RefCell, io::Write, path::PathBuf};

    /// A backend that stores uploads but reports them as failed. Every download returns the last
    /// upload.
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

    /// A review sorts payloads into uploads, reuse, and removals. A damaged remote payload is
    /// uploaded again.
    #[tokio::test]
    async fn preview_lists_upload_reuse_and_removed_destinations() -> Result<()> {
        use brahmin_core::pack::InstallRoot;

        let file = |destination: &str, content: &[u8]| -> Result<PackFile> {
            let (sha256, size_bytes) = hash_reader(content)?;
            Ok(PackFile {
                root: InstallRoot::Game,
                destination: destination.into(),
                sha256,
                size_bytes,
            })
        };
        let kept = file("Data/kept.ba2", b"keep")?;
        let removed = file("Data/removed.ba2", b"old")?;
        let added = file("Data/added.ba2", b"new")?;
        let prior = PackManifest {
            schema_version: 1,
            pack_id: "test".into(),
            version: "1".into(),
            files: vec![kept.clone(), removed.clone()],
            archives: Default::default(),
            nsfw_mods: Default::default(),
            mod_files: Default::default(),
            legacy_xscal: (),
        };
        let (state, _) = release_state(&prior)?;
        let remote = RemotePack {
            root: "/fixture".into(),
            current: Some(CurrentRelease {
                pack_id: "test".into(),
                publication: 1,
                state,
            }),
            prior: Some(prior.clone()),
            listing: [(&kept, Some(kept.size_bytes)), (&added, None)]
                .into_iter()
                .map(|(file, plaintext_size)| {
                    (
                        file.payload_path(),
                        RemoteEntry {
                            path: file.payload_path(),
                            uid: String::new(),
                            parent_uid: String::new(),
                            plaintext_size,
                        },
                    )
                })
                .collect(),
        };
        let incoming = PackManifest {
            files: vec![kept.clone(), added.clone()],
            version: "2".into(),
            ..prior
        };
        let (state, _) = release_state(&incoming)?;
        let drive = LostReply(RefCell::new(b"bad".to_vec()));
        let changes = remote.changes(&drive, "fixture", &incoming, &state).await?;
        assert_eq!(changes.upload_bytes, added.size_bytes);
        assert_eq!(changes.uploads, vec![added]);
        assert_eq!(changes.reused, vec![kept]);
        assert_eq!(changes.removed, vec![removed]);
        assert!(!changes.metadata_only && !changes.no_changes);
        Ok(())
    }

    /// A release whose upload reply was lost is recognised as live and recorded once.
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
