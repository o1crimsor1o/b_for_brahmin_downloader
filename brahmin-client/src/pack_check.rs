//! Pack release checks and payload downloads.
//!
//! A check reads the signed `current.json`, verifies it with the pack's public key, and then reads
//! the manifest it names. The verified record is saved in a state file, and a record with a lower
//! publication number is refused afterwards. Someone who controls the share can therefore not serve
//! an older release.
//!
//! Payloads are downloaded to a cache under their SHA-256. [`pack_install`] changes the game folder
//! only when all of them are complete. It keeps its own copies, so payloads it already has are not
//! downloaded again and the cache can be emptied after an install.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
    sync::atomic::{AtomicU8, Ordering},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    backend::{ProtonBackend, PublicLinkBackend, SharedPathNotFound},
    integrity::{HashingWriter, hash_reader},
    pack::{PackFile, PackManifest},
    release::{CURRENT_RELEASE_PATH, CurrentRelease, ReleaseState, SignedRelease},
    share_settings::ShareAccess,
};
use tempfile::NamedTempFile;

use crate::{
    download::{Cancelled, Progress},
    pack_install::{self, ConfigPolicy, InstallPreview, RunningGameCheck},
};

/// A checked pack, ready to install.
#[cfg(feature = "gui")]
pub struct InstallOffer {
    /// What installing it would change.
    pub review: InstallPreview,
    /// Bytes that still have to be downloaded.
    pub download_bytes: u64,
    /// Names of the optional NSFW mods.
    pub optional: Vec<String>,
}

/// Whether to preview or install.
pub enum InstallMode<'a> {
    /// Sends the offer and changes nothing.
    #[cfg(feature = "gui")]
    Preview(std::sync::mpsc::Sender<InstallOffer>),
    /// Downloads and installs the pack.
    Apply {
        /// What to do with edited configs.
        configs: ConfigPolicy,
        /// Preview the user approved. The install is refused if anything changed since.
        reviewed: Option<&'a InstallPreview>,
    },
}

/// Where and how to install.
pub struct InstallTarget<'a> {
    /// Game folder.
    pub game: &'a Path,
    /// Documents folder with the game's INI.
    pub documents: &'a Path,
    /// Whether to preview or install.
    pub mode: InstallMode<'a>,
    /// Whether the game has to be closed.
    pub running_game: RunningGameCheck,
    /// Progress and cancellation, when a window shows them.
    pub activity: Option<&'a PackActivity>,
    /// Whether to install only one small file, for testing on a small drive.
    pub qa_sample: bool,
    /// Whether to empty the download cache after an install. Set this only for a cache that nothing
    /// else uses.
    pub clear_cache: bool,
}

/// Nothing is installed yet, so the operation can still be cancelled.
const CHECKING_OR_DOWNLOADING: u8 = 0;
/// The user cancelled.
const CANCELLED: u8 = 1;
/// Files are being placed and the operation can no longer be cancelled.
const INSTALLING: u8 = 2;

/// Shared between an install and the window that shows it.
#[derive(Default)]
pub struct PackActivity {
    /// Progress of the download.
    pub progress: Progress,
    /// One of [`CHECKING_OR_DOWNLOADING`], [`CANCELLED`], or [`INSTALLING`].
    state: AtomicU8,
    /// Wakes the operation when it is cancelled.
    #[cfg(feature = "gui")]
    cancellation: tokio::sync::Notify,
}

impl PackActivity {
    /// Cancels the operation. Does nothing once files are being placed.
    #[cfg(feature = "gui")]
    pub fn request_abort(&self) {
        if self
            .state
            .compare_exchange(
                CHECKING_OR_DOWNLOADING,
                CANCELLED,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            self.cancellation.notify_one();
        }
    }

    /// Returns whether cancelling would still have an effect.
    #[cfg(feature = "gui")]
    pub fn can_abort(&self) -> bool {
        self.state.load(Ordering::Acquire) == CHECKING_OR_DOWNLOADING
    }

    /// Returns whether the user cancelled.
    #[cfg(feature = "gui")]
    pub fn is_aborting(&self) -> bool {
        self.state.load(Ordering::Acquire) == CANCELLED
    }

    /// Runs an operation and drops it when the user cancels.
    ///
    /// # Errors
    ///
    /// Returns [`Cancelled`] when the user cancels, or the operation's error.
    #[cfg(feature = "gui")]
    pub async fn until_aborted<T>(
        &self,
        operation: impl std::future::Future<Output = Result<T>>,
    ) -> Result<T> {
        tokio::select! {
            biased;
            _ = self.cancellation.notified() => Err(Cancelled.into()),
            result = operation => result,
        }
    }

    /// Ends the part that can be cancelled.
    ///
    /// # Errors
    ///
    /// Returns [`Cancelled`] when the user cancelled first.
    fn begin_installing(&self) -> Result<()> {
        self.state
            .compare_exchange(
                CHECKING_OR_DOWNLOADING,
                INSTALLING,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .map(|_| ())
            .map_err(|state| {
                debug_assert_eq!(state, CANCELLED);
                Cancelled.into()
            })
    }
}

/// Returns the built-in Viewer link of a pack installer, or the settings from the environment.
pub(crate) fn share_access() -> ShareAccess {
    match option_env!("BRAHMIN_INSTALLER_VIEWER_LINK") {
        Some(link) => ShareAccess {
            link: link.into(),
            password: String::new(),
        },
        None => ShareAccess::from_env(),
    }
}

/// Checks a pack with the default share settings.
///
/// # Errors
///
/// Fails for the same reasons as [`check_release`].
pub async fn run(
    pack: &str,
    key: &str,
    state: &Path,
    cache: Option<&Path>,
    install: Option<InstallTarget<'_>>,
    selection: Option<&std::collections::BTreeSet<String>>,
    optional: Option<std::sync::mpsc::Sender<Vec<String>>>,
) -> Result<()> {
    run_with_access(
        (pack, key),
        state,
        cache,
        install,
        selection,
        optional,
        &share_access(),
    )
    .await
}

/// Checks a pack and does as much as the arguments ask for.
///
/// - `state` is the file that remembers the last verified release
/// - `cache` alone downloads the payloads
/// - `install` previews or installs, and needs `cache`
/// - `selection` names the optional mods to include. `None` keeps the ones that are installed
/// - `optional` receives the names of the optional mods and ends the check there
///
/// # Errors
///
/// Fails when the Viewer link is invalid, or for the same reasons as [`check_release`].
pub async fn run_with_access(
    (pack, key): (&str, &str),
    state: &Path,
    cache: Option<&Path>,
    install: Option<InstallTarget<'_>>,
    selection: Option<&std::collections::BTreeSet<String>>,
    optional: Option<std::sync::mpsc::Sender<Vec<String>>>,
    access: &ShareAccess,
) -> Result<()> {
    access.validate("Set BRAHMIN_SHARE_URL to the pack's Viewer link.")?;
    let backend = PublicLinkBackend::new(access.password()).with_session_reuse();
    check_release(
        &backend,
        (&access.link, pack, key),
        state,
        cache,
        install,
        selection,
        optional,
    )
    .await
}

/// Checks a release with any backend. See [`run_with_access`].
///
/// # Errors
///
/// Fails when another check uses the state file, the release is missing, unavailable, invalid, or
/// older than one already seen, this installer is too old, or a download or install fails.
async fn check_release(
    backend: &impl ProtonBackend,
    (link, pack, key): (&str, &str, &str),
    state: &Path,
    cache: Option<&Path>,
    install: Option<InstallTarget<'_>>,
    selection: Option<&std::collections::BTreeSet<String>>,
    optional: Option<std::sync::mpsc::Sender<Vec<String>>>,
) -> Result<()> {
    let mut lock_path = state.as_os_str().to_os_string();
    lock_path.push(".lock");
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    fs2::FileExt::try_lock_exclusive(&lock).context("another pack check is using this state")?;
    let previous: Option<CurrentRelease> = match fs::read(state) {
        Ok(bytes) => {
            Some(serde_json::from_slice(&bytes).context("reading previous release state")?)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let activity = install.as_ref().and_then(|target| target.activity);
    let progress = activity.map(|activity| &activity.progress);
    describe(progress, "Checking the live release on Proton Drive…");
    let record = match fetch(backend, link, CURRENT_RELEASE_PATH, 64 * 1024).await {
        Err(error) if error.is::<SharedPathNotFound>() => {
            return Err(error.context(
                "This share has no live pack release. Build the installer from the Viewer link for the published pack.",
            ));
        }
        result => result?,
    };
    let signed: SignedRelease = serde_json::from_slice(&record)?;
    let release = signed.verify_with_hex_key(key, pack, previous.as_ref())?;

    if previous.as_ref() != Some(&release) {
        let parent = state
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut temporary = NamedTempFile::new_in(parent)?;
        serde_json::to_writer(temporary.as_file_mut(), &release)?;
        temporary.as_file().sync_all()?;
        temporary.persist(state)?;
    }

    match release.state {
        ReleaseState::Unavailable => anyhow::bail!("This pack is currently unavailable."),
        ReleaseState::Available {
            version,
            manifest_path,
            manifest_sha256,
            minimum_installer_version,
        } => {
            let current = installer_version(env!("CARGO_PKG_VERSION"))?;
            let minimum = installer_version(&minimum_installer_version)?;
            ensure!(
                current >= minimum,
                "this pack requires installer {minimum_installer_version} or newer"
            );
            describe(progress, "Reading the pack manifest…");
            let manifest = fetch(backend, link, &manifest_path, 16 * 1024 * 1024).await?;
            let (actual, _) = hash_reader(manifest.as_slice())?;
            ensure!(
                actual.eq_ignore_ascii_case(&manifest_sha256),
                "pack manifest hash mismatch"
            );
            let manifest: PackManifest = serde_json::from_slice(&manifest)?;
            manifest.validate()?;
            ensure!(
                manifest.pack_id == pack && manifest.version == version,
                "pack manifest identity does not match the release"
            );
            if let Some(optional) = optional {
                optional.send(manifest.nsfw_mods.keys().cloned().collect())?;
                return Ok(());
            }
            #[cfg(feature = "gui")]
            let optional = manifest.nsfw_mods.keys().cloned().collect();
            let selection = match (selection, &install) {
                (Some(selection), _) => selection.clone(),
                (None, Some(target)) => pack_install::installed_options(target.game, &manifest)?,
                (None, None) => Default::default(),
            };
            let manifest = manifest.select(&selection)?;
            if let Some(InstallTarget {
                game,
                documents,
                mode,
                running_game,
                qa_sample,
                clear_cache,
                ..
            }) = install
            {
                let store = pack_install::payload_store(game);
                let manifest = if qa_sample {
                    select_qa_sample(manifest)?
                } else {
                    manifest
                };
                describe(progress, "Reviewing your Fallout 76 files…");
                let (send, receive) = std::sync::mpsc::channel();
                pack_install::run_with_game_check(
                    game,
                    documents,
                    pack_install::Action::Preview {
                        manifest: &manifest,
                        output: send,
                    },
                    running_game,
                )?;
                let review = receive.recv()?;
                let cache = cache.context("Choose a download cache directory.")?;
                match mode {
                    #[cfg(feature = "gui")]
                    InstallMode::Preview(output) => {
                        let download_bytes = if review.up_to_date || !review.conflicts.is_empty() {
                            0
                        } else {
                            describe(progress, "Checking previously downloaded files…");
                            let (_, bytes) = check_cache(&manifest, cache, Some(&store))?;
                            review.check_download_space(game, documents, cache, bytes)?;
                            bytes
                        };
                        output.send(InstallOffer {
                            review,
                            download_bytes,
                            optional,
                        })?;
                        return Ok(());
                    }
                    InstallMode::Apply { configs, reviewed } => {
                        ensure!(
                            reviewed.is_none_or(|approved| approved == &review),
                            "The pack or local files changed. Check the current pack again."
                        );
                        ensure!(
                            review.conflicts.is_empty(),
                            "Move the conflicting files out of the install folders, then check the pack again: {}",
                            review.conflicts.join(", ")
                        );
                        if review.up_to_date {
                            println!("Pack is up to date.");
                            return Ok(());
                        }
                        describe(progress, "Checking previously downloaded files…");
                        let (_, download_bytes) = check_cache(&manifest, cache, Some(&store))?;
                        review.check_download_space(game, documents, cache, download_bytes)?;
                        stage_payloads(backend, link, &manifest, cache, Some(&store), progress)
                            .await?;
                        if let Some(activity) = activity {
                            activity.begin_installing()?;
                        }
                        if let Some(progress) = progress {
                            progress.start_total(0);
                        }
                        describe(progress, "Installing verified pack files…");
                        pack_install::run_with_game_check(
                            game,
                            documents,
                            pack_install::Action::Apply {
                                manifest: &manifest,
                                cache,
                                configs,
                                reviewed: Some(&review),
                            },
                            running_game,
                        )?;
                        if clear_cache {
                            pack_install::remove_payloads(cache, |_, _| false);
                        }
                        println!("Pack files installed.");
                    }
                }
            } else if let Some(cache) = cache {
                stage_payloads(backend, link, &manifest, cache, None, None).await?;
            }
            println!(
                "Verified pack {version}, publication {}.",
                release.publication
            );
        }
    }
    Ok(())
}

/// Parses a `major.minor.patch` version for comparison.
///
/// # Errors
///
/// Fails when the version has another form.
fn installer_version(value: &str) -> Result<(u64, u64, u64)> {
    let parts: Vec<_> = value.split('.').collect();
    let [major, minor, patch] = parts.as_slice() else {
        anyhow::bail!("installer versions must use major.minor.patch");
    };
    Ok((major.parse()?, minor.parse()?, patch.parse()?))
}

/// Downloads a small file into memory.
///
/// # Errors
///
/// Fails when it cannot be downloaded within a minute or is larger than `limit` bytes.
async fn fetch(
    backend: &impl ProtonBackend,
    share: &str,
    path: &str,
    limit: usize,
) -> Result<Vec<u8>> {
    let mut bytes = MetadataBuffer {
        bytes: Vec::new(),
        limit,
    };
    tokio::time::timeout(
        Duration::from_secs(60),
        backend.download_file_stream(share, path, &mut bytes, None),
    )
    .await
    .with_context(|| format!("Proton Drive timed out while checking {path}"))??;
    Ok(bytes.bytes)
}

/// A memory buffer with a size limit.
struct MetadataBuffer {
    /// Bytes received so far.
    bytes: Vec<u8>,
    /// Most bytes to accept.
    limit: usize,
}

impl Write for MetadataBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.bytes.len() {
            return Err(io::Error::other("pack metadata exceeds its size limit"));
        }
        self.bytes.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Cuts a manifest down to its smallest archive, or its smallest file when no archive is small
/// enough.
///
/// # Errors
///
/// Fails when every file is larger than 64 MiB.
fn select_qa_sample(mut manifest: PackManifest) -> Result<PackManifest> {
    /// Largest file used as a sample, in bytes.
    const MAX_SAMPLE_BYTES: u64 = 64 * 1024 * 1024;
    let archive_name = |file: &brahmin_core::pack::PackFile| {
        manifest
            .archives
            .archive2
            .iter()
            .chain(&manifest.archives.index)
            .any(|name| {
                file.root == brahmin_core::pack::InstallRoot::Game
                    && file
                        .destination
                        .eq_ignore_ascii_case(&format!("Data/{name}"))
            })
    };
    let sample = manifest
        .files
        .iter()
        .filter(|file| file.size_bytes > 0 && file.size_bytes <= MAX_SAMPLE_BYTES)
        .min_by_key(|file| (!archive_name(file), file.size_bytes))
        .cloned()
        .context("This pack has no file of 64 MiB or smaller for a QA download.")?;
    let keep_archive = |name: &String| {
        sample.root == brahmin_core::pack::InstallRoot::Game
            && sample
                .destination
                .eq_ignore_ascii_case(&format!("Data/{name}"))
    };
    manifest.archives.archive2.retain(keep_archive);
    manifest.archives.index.retain(keep_archive);
    manifest.files = vec![sample];
    manifest.mod_files.clear();
    manifest.validate()?;
    Ok(manifest)
}

/// Returns the payloads to download, each once, and their total size in bytes.
///
/// Hashes what is in the cache and in `store`, the installer's copies in the game folder. Creates
/// the cache folder if needed.
///
/// # Errors
///
/// Fails when the cache cannot be read or written, or its drive is too full.
fn check_cache<'a>(
    manifest: &'a PackManifest,
    cache: &Path,
    store: Option<&Path>,
) -> Result<(Vec<&'a PackFile>, u64)> {
    fs::create_dir_all(cache).context("Creating the download cache")?;
    let mut seen = std::collections::BTreeSet::new();
    let mut missing = Vec::new();
    for file in &manifest.files {
        if !seen.insert(&file.sha256) {
            continue;
        }
        let mut found = false;
        for folder in [Some(cache), store].into_iter().flatten() {
            found = found || pack_install::matches(&folder.join(&file.sha256), file)?;
        }
        if !found {
            missing.push(file);
        }
    }
    let required = pack_install::bytes_required(missing.iter().map(|file| Ok(file.size_bytes)))?;
    if required > 0 {
        NamedTempFile::new_in(cache)
            .context("Cannot write to the download cache. Check its permissions.")?;
    }
    pack_install::check_space(cache, required, "download cache drive")?;
    Ok((missing, required))
}

/// Sets the progress text, if there is progress to show.
fn describe(progress: Option<&Progress>, message: &str) {
    if let Some(progress) = progress {
        progress.set_detail(message.into());
    }
}

/// Downloads the payloads that neither the cache nor `store` has into the cache, naming each by its
/// hash.
///
/// # Errors
///
/// Fails when space is short or a payload cannot be downloaded or verified. Payloads that are
/// already complete stay.
async fn stage_payloads(
    backend: &impl ProtonBackend,
    link: &str,
    manifest: &PackManifest,
    cache: &Path,
    store: Option<&Path>,
    progress: Option<&Progress>,
) -> Result<()> {
    let (missing, bytes) = check_cache(manifest, cache, store)?;
    if let Some(progress) = progress {
        progress.start_total(bytes);
    }
    for file in missing {
        let destination = cache.join(&file.sha256);
        if let Some(progress) = progress {
            progress.set_detail(format!("Downloading {}", file.destination));
        }
        let mut temporary = NamedTempFile::new_in(cache)?;
        let mut writer = HashingWriter::new(temporary.as_file_mut());
        let mut remaining = file.size_bytes;
        let mut limit = |size: usize| -> io::Result<()> {
            remaining = remaining
                .checked_sub(size as u64)
                .ok_or_else(|| io::Error::other("pack payload exceeds its declared size"))?;
            if let Some(progress) = progress {
                progress.add_transferred(size as u64);
            }
            Ok(())
        };
        backend
            .download_file_stream(link, &file.payload_path(), &mut writer, Some(&mut limit))
            .await?;
        if let Some(progress) = progress {
            progress.set_detail(format!("Verifying {}", file.destination));
        }
        writer.flush()?;
        ensure!(
            remaining == 0 && writer.finish() == file.sha256,
            "pack payload verification failed: {}",
            file.destination
        );
        temporary.as_file().sync_all()?;
        temporary.persist(destination)?;
    }
    Ok(())
}

#[cfg(all(test, feature = "gui"))]
mod tests {
    use std::{collections::BTreeMap, sync::mpsc};

    use brahmin_core::{
        backend::{RateLimiter, RemoteEntry},
        pack::InstallRoot,
    };

    use super::*;

    /// A QA sample keeps one small archive with its INI entry, and a pack without a small file is
    /// refused.
    #[test]
    fn qa_uses_one_small_archive_and_its_config_entry() -> Result<()> {
        let file = |destination: &str, size_bytes| PackFile {
            root: InstallRoot::Game,
            destination: destination.into(),
            sha256: format!("{size_bytes:064x}"),
            size_bytes,
        };
        let mut manifest = PackManifest {
            schema_version: 1,
            pack_id: "fixture".into(),
            version: "1".into(),
            files: vec![
                file("Data/large.ba2", 128 * 1024 * 1024),
                file("Data/sample.ba2", 1024),
                file("Data/settings.ini", 1),
            ],
            archives: brahmin_core::pack::ArchiveLists {
                archive2: vec!["large.ba2".into(), "sample.ba2".into()],
                index: Vec::new(),
            },
            nsfw_mods: BTreeMap::new(),
            mod_files: BTreeMap::from([("fixture".into(), vec!["Data/sample.ba2".into()])]),
            legacy_xscal: (),
        };
        let sampled = select_qa_sample(manifest.clone())?;
        assert_eq!(sampled.files, [file("Data/sample.ba2", 1024)]);
        assert_eq!(sampled.archives.archive2, ["sample.ba2"]);
        manifest
            .files
            .retain(|file| file.size_bytes > 64 * 1024 * 1024);
        assert!(select_qa_sample(manifest).is_err());
        Ok(())
    }

    /// An in-memory share.
    #[derive(Default)]
    struct Fixture(BTreeMap<String, Vec<u8>>);

    impl ProtonBackend for Fixture {
        async fn list_shared_folder(&self, _: &str) -> Result<Vec<RemoteEntry>> {
            Ok(Vec::new())
        }

        async fn download_file_stream(
            &self,
            _: &str,
            path: &str,
            writer: &mut dyn Write,
            limiter: Option<&mut RateLimiter<'_>>,
        ) -> Result<()> {
            let bytes = self.0.get(path).ok_or(SharedPathNotFound)?;
            if let Some(limit) = limiter {
                limit(bytes.len())?;
            }
            writer.write_all(bytes)?;
            Ok(())
        }
    }

    /// A cancel stops a waiting operation, and is ignored once files are being placed.
    #[tokio::test]
    async fn abort_cancels_waiting_but_cannot_interrupt_installing() -> Result<()> {
        let checking = PackActivity::default();
        checking.request_abort();
        assert!(
            checking
                .until_aborted(std::future::pending::<Result<()>>())
                .await
                .unwrap_err()
                .is::<Cancelled>()
        );
        assert!(checking.begin_installing().unwrap_err().is::<Cancelled>());

        let installing = PackActivity::default();
        installing.begin_installing()?;
        installing.request_abort();
        installing.until_aborted(async { Ok(()) }).await?;
        Ok(())
    }

    /// A cancel during a download keeps finished payloads and leaves no partial file.
    #[tokio::test]
    async fn abort_preserves_verified_downloads_and_discards_the_partial_file() -> Result<()> {
        /// A share that cancels the operation halfway through one payload.
        struct Interruptible<'a> {
            /// The files.
            drive: Fixture,
            /// Path of the payload to stop at.
            pause_at: String,
            /// Operation to cancel.
            activity: &'a PackActivity,
        }

        impl ProtonBackend for Interruptible<'_> {
            async fn list_shared_folder(&self, _: &str) -> Result<Vec<RemoteEntry>> {
                Ok(Vec::new())
            }

            async fn download_file_stream(
                &self,
                share: &str,
                path: &str,
                writer: &mut dyn Write,
                limiter: Option<&mut RateLimiter<'_>>,
            ) -> Result<()> {
                if path == self.pause_at {
                    limiter.context("expected a transfer limiter")?(2)?;
                    writer.write_all(b"pa")?;
                    self.activity.request_abort();
                    std::future::pending::<Result<()>>().await
                } else {
                    self.drive
                        .download_file_stream(share, path, writer, limiter)
                        .await
                }
            }
        }

        let cache = tempfile::tempdir()?;
        let activity = PackActivity::default();
        let mut files = Vec::new();
        let mut drive = Fixture::default();
        for (destination, bytes) in [("one.ba2", b"done".as_slice()), ("two.ba2", b"partial")] {
            let (sha256, size_bytes) = hash_reader(bytes)?;
            let file = PackFile {
                root: InstallRoot::Game,
                destination: destination.into(),
                sha256,
                size_bytes,
            };
            drive.0.insert(file.payload_path(), bytes.to_vec());
            files.push(file);
        }
        let drive = Interruptible {
            drive,
            pause_at: files[1].payload_path(),
            activity: &activity,
        };
        let manifest = PackManifest {
            schema_version: 1,
            pack_id: "fixture".into(),
            version: "1".into(),
            files,
            archives: Default::default(),
            nsfw_mods: Default::default(),
            mod_files: Default::default(),
            legacy_xscal: (),
        };
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            activity.until_aborted(stage_payloads(
                &drive,
                "fixture-link",
                &manifest,
                cache.path(),
                None,
                Some(&activity.progress),
            )),
        )
        .await?;
        assert!(result.unwrap_err().is::<Cancelled>());
        assert_eq!(activity.progress.counts(), (6, 11));
        assert_eq!(
            fs::read(cache.path().join(&manifest.files[0].sha256))?,
            b"done"
        );
        assert_eq!(fs::read_dir(cache.path())?.count(), 1);
        Ok(())
    }

    /// An optional mod is installed only when chosen, and configuring the game keeps other INI
    /// settings.
    #[tokio::test]
    async fn live_pack_preview_and_install_respect_optional_choices() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let game = dir.path().join("game");
        let documents = dir.path().join("documents");
        let cache = dir.path().join("cache");
        let state = dir.path().join("release.json");
        fs::create_dir(&game)?;
        fs::create_dir(&documents)?;
        let mut drive = Fixture::default();
        let seed = [9; 32];
        let key = SignedRelease::public_key_for_seed(&seed);
        let pack = "fixture";
        let mut files = Vec::new();
        for (destination, bytes) in [
            ("Data/base.ba2", b"base".as_slice()),
            ("Data/optional.ba2", b"option"),
        ] {
            let (sha256, size_bytes) = hash_reader(bytes)?;
            let file = PackFile {
                root: InstallRoot::Game,
                destination: destination.into(),
                sha256,
                size_bytes,
            };
            drive.0.insert(file.payload_path(), bytes.to_vec());
            files.push(file);
        }
        let manifest = PackManifest {
            schema_version: 1,
            pack_id: pack.into(),
            version: "1".into(),
            files,
            archives: Default::default(),
            nsfw_mods: BTreeMap::from([(
                "Optional fixture".into(),
                vec!["Data/optional.ba2".into()],
            )]),
            mod_files: BTreeMap::from([(
                "Optional fixture".into(),
                vec!["Data/optional.ba2".into()],
            )]),
            legacy_xscal: (),
        };
        let manifest_bytes = serde_json::to_vec(&manifest)?;
        let (hash, _) = hash_reader(manifest_bytes.as_slice())?;
        let path = format!("pack/releases/{hash}.json");
        let release = CurrentRelease {
            pack_id: pack.into(),
            publication: 1,
            state: ReleaseState::Available {
                version: "1".into(),
                manifest_path: path.clone(),
                manifest_sha256: hash,
                minimum_installer_version: "0.32.0".into(),
            },
        };
        drive.0.insert(path, manifest_bytes);
        drive.0.insert(
            CURRENT_RELEASE_PATH.into(),
            serde_json::to_vec(&SignedRelease::sign_with_seed(&release, &seed)?)?,
        );
        let verify = ("fixture-link", pack, key.as_str());
        let (send, receive) = mpsc::channel();
        check_release(
            &drive,
            verify,
            &state,
            Some(&cache),
            Some(InstallTarget {
                game: &game,
                documents: &documents,
                mode: InstallMode::Preview(send),
                running_game: RunningGameCheck::RequireClosed,
                activity: None,
                qa_sample: false,
                clear_cache: true,
            }),
            None,
            None,
        )
        .await?;
        let offer = receive.recv()?;
        assert_eq!(offer.optional, ["Optional fixture"]);
        assert_eq!(offer.download_bytes, 4);

        let apply = |review| InstallMode::Apply {
            configs: ConfigPolicy::Keep,
            reviewed: review,
        };
        check_release(
            &drive,
            verify,
            &state,
            Some(&cache),
            Some(InstallTarget {
                game: &game,
                documents: &documents,
                mode: apply(Some(&offer.review)),
                running_game: RunningGameCheck::Ignore,
                activity: None,
                qa_sample: false,
                clear_cache: true,
            }),
            None,
            None,
        )
        .await?;
        assert_eq!(fs::read(game.join("Data/base.ba2"))?, b"base");
        let ini = documents.join("Fallout76Custom.ini");
        let original = "[Display]\nfDefaultWorldFOV=90\n";
        fs::write(&ini, original)?;
        crate::pack_gui::configure_installed_game(
            &game,
            &documents,
            true,
            RunningGameCheck::RequireClosed,
        )?;
        assert!(fs::read_to_string(&ini)?.contains("fDefaultWorldFOV=90"));
        assert_eq!(
            fs::read_to_string(documents.join("Fallout76Custom.ini.brahmin-backup"))?,
            original
        );

        assert!(!game.join("Data/optional.ba2").exists());

        let chosen = ["Optional fixture".into()].into_iter().collect();
        check_release(
            &drive,
            verify,
            &state,
            Some(&cache),
            Some(InstallTarget {
                game: &game,
                documents: &documents,
                mode: apply(None),
                running_game: RunningGameCheck::RequireClosed,
                activity: None,
                qa_sample: false,
                clear_cache: true,
            }),
            Some(&chosen),
            None,
        )
        .await?;
        assert_eq!(fs::read(game.join("Data/optional.ba2"))?, b"option");
        assert_eq!(fs::read_dir(&cache)?.count(), 0);

        // Without a list of choices, the optional mod stays and is repaired without a download.
        fs::remove_file(game.join("Data/optional.ba2"))?;
        drive
            .0
            .retain(|path, _| !path.starts_with("pack/payloads/"));
        check_release(
            &drive,
            verify,
            &state,
            Some(&cache),
            Some(InstallTarget {
                game: &game,
                documents: &documents,
                mode: apply(None),
                running_game: RunningGameCheck::RequireClosed,
                activity: None,
                qa_sample: false,
                clear_cache: false,
            }),
            None,
            None,
        )
        .await?;
        assert_eq!(fs::read(game.join("Data/optional.ba2"))?, b"option");
        Ok(())
    }

    /// A share without a release gives an error that says how to fix it.
    #[tokio::test]
    async fn missing_release_points_to_live_pack_setup() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let error = check_release(
            &Fixture::default(),
            ("fixture-link", "pack", "key"),
            &dir.path().join("release.json"),
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("no live pack release"));
        Ok(())
    }
}
