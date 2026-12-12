//! Verified mod downloads, updates, and removal.
//!
//! Files are downloaded to `.staging` inside the mods folder and checked against the catalog's
//! SHA-256. Nothing in the library changes until every file of a mod is verified.
//!
//! `.staging` holds:
//!
//! - `verified/`: complete files named by hash, kept so that a cancelled download can continue
//! - `partial/`: files being downloaded, cleared at the next start
//! - a journal of the install in progress, used to finish it after a crash
//! - a record of what was installed, used for updates and removal
//! - `client.lock`, held while an operation runs

use std::{
    collections::{HashMap, HashSet},
    fmt,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, BufReader, BufWriter, ErrorKind, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    backend::{ProtonBackend, SharedPathNotFound},
    client_state::{
        DOWNLOAD_QUEUE_FILENAME, DownloadQueue, DownloadStatus, INSTALLED_MODS_FILENAME,
        InstalledFile, InstalledMod, InstalledMods, QueuedFile, QueuedMod,
    },
    integrity::{HashingWriter, hash_reader, is_sha256},
    manifest::{
        MANIFEST_FILENAME, Manifest, ManifestFile, Mod, UpdatePolicy, validate_destinations,
    },
    size::format_bytes,
};
use tempfile::{NamedTempFile, PathPersistError, TempPath};

#[cfg(feature = "gui")]
use brahmin_core::client_state::{QUEUED_MODS_FILENAME, QueuedMods};

/// Largest catalog that is downloaded, in bytes.
const MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
/// Free space left over after a download, in bytes.
pub(crate) const DISK_RESERVE: u64 = 512 * 1024 * 1024;
/// Times a file is tried before its download fails.
const ATTEMPTS: usize = 3;
/// Waits between the tries.
#[cfg(not(test))]
const RETRY_DELAYS: [Duration; ATTEMPTS - 1] = [Duration::from_secs(2), Duration::from_secs(5)];
/// No waits in tests.
#[cfg(test)]
const RETRY_DELAYS: [Duration; ATTEMPTS - 1] = [Duration::ZERO; ATTEMPTS - 1];

/// Downloads and validates the public catalog.
///
/// # Errors
///
/// Fails when the share has no catalog, it cannot be downloaded within a minute, or it is too large
/// or invalid.
pub async fn load_manifest(backend: &impl ProtonBackend, link: &str) -> Result<Manifest> {
    let mut bytes = Vec::new();
    let mut writer = LimitedWriter::new(&mut bytes, MANIFEST_BYTES);
    let fetched = tokio::time::timeout(
        Duration::from_secs(60),
        backend.download_file_stream(link, MANIFEST_FILENAME, &mut writer, None),
    )
    .await
    .context("Timed out after 60 seconds while loading the mod catalog from Proton Drive")?;
    if let Err(error) = fetched {
        if error.is::<SharedPathNotFound>() {
            return Err(error.context(format!(
                "No mod catalog ({MANIFEST_FILENAME}) on this share. If you published a mod pack, open its pack installer. For individual mods, use the Viewer link for the published catalog."
            )));
        }
        return Err(error);
    }
    let manifest: Manifest =
        serde_json::from_slice(&bytes).context("parsing the public mod catalog")?;
    manifest.validate()?;
    Ok(manifest)
}

/// Returned when the user cancels. Verified staged files stay for the next attempt.
#[derive(Debug)]
pub struct Cancelled;

impl fmt::Display for Cancelled {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(
            "Download cancelled. Verified files are kept and reused by the next download.",
        )
    }
}

impl std::error::Error for Cancelled {}

/// Shared between the download worker and the interface that displays it.
///
/// Progress of one download or queue.
#[derive(Default)]
pub struct Progress {
    /// Bytes in the current set of files.
    total: AtomicU64,
    /// Bytes done in the current set, downloaded or reused.
    done: AtomicU64,
    /// Bytes downloaded across all sets, including failed tries.
    transferred: AtomicU64,
    /// Whether the user cancelled.
    cancelled: AtomicBool,
    /// What is happening now.
    detail: Mutex<String>,
    /// Item of a longer job, or empty.
    step: Mutex<String>,
    /// When the first byte arrived, for the average speed.
    first_byte: Mutex<Option<Instant>>,
}

impl Progress {
    /// Asks the download to stop. It stops at the next write or wait.
    #[cfg(any(feature = "gui", test))]
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    /// Returns whether the user cancelled.
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Sets the text for what is happening now.
    pub(crate) fn set_detail(&self, detail: String) {
        *self.detail.lock().unwrap_or_else(PoisonError::into_inner) = detail;
    }

    /// Names the current item of a longer job, such as "Mod 2 of 5", ahead of the detail.
    #[cfg(feature = "gui")]
    pub fn set_step(&self, step: String) {
        *self.step.lock().unwrap_or_else(PoisonError::into_inner) = step;
    }

    /// Starts counting a new set of files. The transfer rate keeps counting across sets.
    pub(crate) fn start_total(&self, total: u64) {
        self.done.store(0, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
    }

    /// Counts bytes that did not have to be downloaded.
    fn add_reused(&self, bytes: u64) {
        self.done.fetch_add(bytes, Ordering::Relaxed);
    }

    /// Counts downloaded bytes.
    pub(crate) fn add_transferred(&self, bytes: u64) {
        self.first_byte
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(Instant::now);
        self.done.fetch_add(bytes, Ordering::Relaxed);
        self.transferred.fetch_add(bytes, Ordering::Relaxed);
    }

    /// Discards the bytes of a failed attempt from the completed total.
    fn retract(&self, bytes: u64) {
        self.done.fetch_sub(bytes, Ordering::Relaxed);
    }

    /// Returns the step and detail text.
    pub(crate) fn description(&self) -> String {
        let step = self
            .step
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let detail = self
            .detail
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if step.is_empty() {
            detail
        } else {
            format!("{step} · {detail}")
        }
    }

    /// Returns the bytes done and the total.
    #[cfg(feature = "gui")]
    pub(crate) fn counts(&self) -> (u64, u64) {
        (
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }

    /// Returns one line with the text, the totals, and the average speed.
    pub fn summary(&self) -> String {
        let detail = self.description();
        let total = self.total.load(Ordering::Relaxed);
        let mut summary = if total == 0 {
            detail
        } else {
            format!(
                "{detail} · {} of {}",
                format_bytes(self.done.load(Ordering::Relaxed).min(total)),
                format_bytes(total)
            )
        };
        let elapsed = self
            .first_byte
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .map(|start| start.elapsed().as_secs_f64())
            .filter(|seconds| *seconds >= 1.0);
        if let Some(seconds) = elapsed {
            let rate = self.transferred.load(Ordering::Relaxed) as f64 / seconds;
            summary.push_str(&format!(" · {}/s", format_bytes(rate as u64)));
        }
        if self.is_cancelled() {
            summary.push_str(" · cancelling");
        }
        summary
    }
}

/// What an install did.
#[derive(Default)]
pub struct InstallResult {
    /// Files placed.
    pub installed: usize,
    /// Existing configs that were kept.
    pub preserved: usize,
    /// Files that already had the right contents.
    pub unchanged: usize,
    /// Files of the earlier version that were dropped.
    pub removed: Removal,
    /// Message about an interrupted install that was finished first.
    pub recovered: Option<String>,
}

/// Old files of a mod: deleted, or kept because the user changed them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Removal {
    /// Files deleted.
    pub deleted: usize,
    /// Files kept because they were changed.
    pub kept: usize,
}

impl Removal {
    /// Adds another result to this one.
    fn add(&mut self, other: Self) {
        self.deleted += other.deleted;
        self.kept += other.kept;
    }
}

impl fmt::Display for Removal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "removed {} files", self.deleted)?;
        if self.kept > 0 {
            write!(formatter, ", kept {} you changed", self.kept)?;
        }
        Ok(())
    }
}

/// The result of uninstalling one or more mods.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Uninstalled {
    /// IDs of the mods that were removed.
    pub mods: Vec<String>,
    /// What happened to their files.
    pub removed: Removal,
}

impl fmt::Display for Uninstalled {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "Uninstalled {} · {}",
            self.mods.join(", "),
            self.removed
        )
    }
}

impl fmt::Display for InstallResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(recovered) = &self.recovered {
            write!(formatter, "{recovered}. ")?;
        }
        write!(
            formatter,
            "Installed {} files, preserved {} existing files, {} already up to date",
            self.installed, self.preserved, self.unchanged
        )?;
        if self.removed != Removal::default() {
            write!(
                formatter,
                ", {} the new version no longer has",
                self.removed
            )?;
        }
        Ok(())
    }
}

/// Names the mods whose install was interrupted before every file was placed.
///
/// # Errors
///
/// Fails when the journal cannot be read.
#[cfg(any(feature = "gui", test))]
pub fn interrupted_install(root: &Path) -> Result<Option<String>> {
    let journal = root.join(".staging").join(DOWNLOAD_QUEUE_FILENAME);
    let Some(queue) = read_journal(&journal)? else {
        return Ok(None);
    };
    Ok(Some(
        queue
            .mods
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>()
            .join(", "),
    ))
}

/// Verified files kept for later downloads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeptDownloads {
    /// Number of files.
    pub files: usize,
    /// Total size in bytes.
    pub bytes: u64,
}

impl fmt::Display for KeptDownloads {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} kept downloads ({})",
            self.files,
            format_bytes(self.bytes)
        )
    }
}

/// Counts the verified copies kept for later downloads without changing them.
///
/// # Errors
///
/// Fails when the folder cannot be read.
#[cfg(any(feature = "gui", test))]
pub fn kept_downloads(root: &Path) -> Result<KeptDownloads> {
    let mut kept = KeptDownloads::default();
    for (_, size) in verified_files(&root.join(".staging").join("verified"))? {
        kept.files += 1;
        kept.bytes = kept.bytes.saturating_add(size);
    }
    Ok(kept)
}

/// Deletes the verified copies kept for later downloads. Refuses while an
/// interrupted install still needs them.
///
/// # Errors
///
/// Fails when an interrupted install needs the files, another downloader is running, or a file
/// cannot be deleted.
pub fn clear_kept_downloads(root: &Path) -> Result<KeptDownloads> {
    let root = root.canonicalize().context("opening the mods directory")?;
    if metadata(&root.join(".staging"))?.is_none() {
        return Ok(KeptDownloads::default());
    }
    let (staging, _lock) = Staging::open(&root)?;
    ensure!(
        read_journal(&staging.journal)?.is_none(),
        "An interrupted install still needs the kept downloads. Download any mod to finish it, then clear kept downloads."
    );
    let mut cleared = KeptDownloads::default();
    for (path, size) in verified_files(&staging.verified)? {
        fs::remove_file(&path).with_context(|| format!("removing {path:?}"))?;
        cleared.files += 1;
        cleared.bytes = cleared.bytes.saturating_add(size);
    }
    Ok(cleared)
}

/// The mods queued for download in `root`, in order. Empty when nothing is queued.
///
/// # Errors
///
/// Fails when the saved queue cannot be read or has an unknown schema version.
#[cfg(feature = "gui")]
pub fn queued_mods(root: &Path) -> Result<Vec<String>> {
    let path = root.join(".staging").join(QUEUED_MODS_FILENAME);
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("opening {path:?}")),
    };
    let queue: QueuedMods = serde_json::from_reader(BufReader::new(file))
        .with_context(|| format!("reading the download queue {path:?}"))?;
    ensure!(
        queue.schema_version == QueuedMods::SCHEMA_VERSION,
        "unsupported download queue schema version {}",
        queue.schema_version
    );
    Ok(queue.mods)
}

/// Saves the download queue for `root`, or removes the file when the queue is empty.
///
/// # Errors
///
/// Fails when the queue cannot be saved or removed.
#[cfg(feature = "gui")]
pub fn save_queued_mods(root: &Path, ids: &[String]) -> Result<()> {
    let base = root.join(".staging");
    let path = base.join(QUEUED_MODS_FILENAME);
    if ids.is_empty() {
        return match fs::remove_file(&path) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                Err(error).with_context(|| format!("removing {path:?}"))
            }
            _ => Ok(()),
        };
    }
    ensure_directory(&base, true)?;
    let queue = QueuedMods {
        schema_version: QueuedMods::SCHEMA_VERSION,
        mods: ids.to_vec(),
    };
    write_json(
        &path,
        &serde_json::to_vec_pretty(&queue)?,
        "saving the download queue",
    )
}

/// Reads what the downloader installed into `root`. An empty record when nothing was installed yet.
///
/// # Errors
///
/// Fails when the record cannot be read or has an unknown schema version.
pub fn installed_mods(root: &Path) -> Result<InstalledMods> {
    read_installed(&root.join(".staging").join(INSTALLED_MODS_FILENAME))
}

/// Removes the files the downloader installed for each mod and forgets the mods. Files that another installed mod
/// also uses, or that the user changed, stay.
///
/// # Errors
///
/// Fails when an interrupted install has to finish first, a mod was not installed by the
/// downloader, another downloader is running, or a file cannot be deleted. Mods removed before the
/// failure stay removed.
pub fn uninstall(root: &Path, ids: &[String]) -> Result<Uninstalled> {
    let root = root.canonicalize().context("opening the mods directory")?;
    let (staging, _lock) = Staging::open(&root)?;
    ensure!(
        read_journal(&staging.journal)?.is_none(),
        "An interrupted install must finish first. Download any mod to finish it, then uninstall."
    );
    let mut record = read_installed(&staging.record)?;
    let mut result = Uninstalled::default();
    for id in ids {
        let entry = record
            .mods
            .get(id)
            .with_context(|| format!("{id:?} was not installed by the downloader"))?
            .clone();
        result.removed.add(remove_unused(
            &root,
            &record,
            id,
            &entry.files,
            &HashSet::new(),
        )?);
        record.mods.remove(id);
        write_json(
            &staging.record,
            &serde_json::to_vec_pretty(&record)?,
            "saving the installed mods record",
        )?;
        result.mods.push(id.clone());
    }
    Ok(result)
}

/// Reads an install record, or returns an empty one when the file does not exist.
///
/// # Errors
///
/// Fails when the record cannot be read or has an unknown schema version.
fn read_installed(path: &Path) -> Result<InstalledMods> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(InstalledMods {
                schema_version: InstalledMods::SCHEMA_VERSION,
                ..InstalledMods::default()
            });
        }
        Err(error) => return Err(error).with_context(|| format!("opening {path:?}")),
    };
    let record: InstalledMods = serde_json::from_reader(BufReader::new(file))
        .with_context(|| format!("reading the installed mods record {path:?}"))?;
    ensure!(
        record.schema_version == InstalledMods::SCHEMA_VERSION,
        "unsupported installed mods record schema version {}",
        record.schema_version
    );
    Ok(record)
}

/// Deletes each recorded file that `keep` (lowercase names) doesn't list and no other installed mod uses, if it
/// still has the recorded contents.
///
/// # Errors
///
/// Fails when a path is unsafe or a file cannot be read or deleted.
fn remove_unused(
    root: &Path,
    record: &InstalledMods,
    mod_id: &str,
    files: &[InstalledFile],
    keep: &HashSet<String>,
) -> Result<Removal> {
    let mut removal = Removal::default();
    for file in files {
        if keep.contains(&file.filename.to_lowercase())
            || record.referenced_by_other_mod(mod_id, &file.filename)
        {
            continue;
        }
        let path = destination(root, &file.filename, false)?;
        if !existing_regular_file(&path)? {
            continue;
        }
        if matches_contents(&path, &file.sha256, file.size_bytes)? {
            fs::remove_file(&path).with_context(|| format!("removing {path:?}"))?;
            removal.deleted += 1;
        } else {
            removal.kept += 1;
        }
    }
    Ok(removal)
}

/// Lists the files in the verified folder with their sizes. A missing folder counts as empty.
///
/// # Errors
///
/// Fails when the folder cannot be read.
fn verified_files(directory: &Path) -> Result<Vec<(PathBuf, u64)>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("reading {directory:?}")),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.with_context(|| format!("reading {directory:?}"))?;
        if entry.file_type()?.is_file() {
            files.push((entry.path(), entry.metadata()?.len()));
        }
    }
    Ok(files)
}

/// Installs or updates a mod in the folder `root`.
///
/// An interrupted install is finished first. Configs marked install-if-missing are kept when they
/// exist. After a failure before the files are placed, the library is as it was.
///
/// # Errors
///
/// Fails when the mod is invalid, another downloader is running, space is short, or a file cannot
/// be verified or placed. Returns [`Cancelled`] when the user cancels.
pub async fn install(
    backend: &impl ProtonBackend,
    link: &str,
    entry: &Mod,
    root: &Path,
    progress: &Progress,
) -> Result<InstallResult> {
    validate_destinations(
        entry
            .files
            .iter()
            .map(|file| (entry.id.as_str(), file.filename.as_str())),
    )?;
    let root = root.canonicalize().context("opening the mods directory")?;
    ensure!(
        root.is_dir(),
        "mods directory must be an existing directory"
    );
    let (staging, _lock) = Staging::open(&root)?;
    let mut result = InstallResult {
        ..InstallResult::default()
    };
    if let Some((message, removed)) = staging.recover(&root, progress)? {
        result.recovered = Some(message);
        result.removed = removed;
    }

    progress.set_detail(format!("Checking installed files for {}", entry.name));
    let mut total = 0_u64;
    let mut pending = Vec::new();
    let mut in_place = Vec::new();
    let mut kept_configs = HashSet::new();
    for file in &entry.files {
        let path = destination(&root, &file.filename, false)?;
        if existing_regular_file(&path)? {
            if file.update_policy == UpdatePolicy::InstallIfMissing {
                result.preserved += 1;
                kept_configs.insert(file.filename.to_lowercase());
                in_place.push(queued(file, DownloadStatus::Preserved));
                continue;
            }
            if matches_file(&path, file)? {
                result.unchanged += 1;
                in_place.push(queued(file, DownloadStatus::Verified));
                continue;
            }
        }
        total = total
            .checked_add(file.size_bytes)
            .context("bundle size overflow")?;
        pending.push(file.clone());
    }
    if !pending.is_empty() {
        progress.start_total(total);
        let journal = QueuedMod {
            id: entry.id.clone(),
            version: entry.version.clone(),
            files: pending
                .iter()
                .map(|file| queued(file, DownloadStatus::Verified))
                .collect(),
            in_place: Some(in_place),
        };
        let (installed, preserved) =
            download_and_place(backend, link, entry, &root, &staging, journal, progress).await?;
        result.installed += installed;
        result.preserved += preserved;
    }
    result.removed.add(staging.record_install(
        &root,
        &entry.id,
        &entry.version,
        &entry.files,
        &kept_configs,
    )?);
    if !pending.is_empty() {
        staging.clear_journal()?;
    }
    Ok(result)
}

/// Returns a journal entry for a file.
fn queued(file: &ManifestFile, status: DownloadStatus) -> QueuedFile {
    QueuedFile {
        file: file.clone(),
        status,
    }
}

/// Downloads and verifies every file that `journal` lists to place, then places them and leaves the
/// journal for [`Staging::clear_journal`].
///
/// Returns the number of files installed and preserved.
///
/// # Errors
///
/// Fails when space is short, a destination is unsafe, or a file cannot be downloaded, verified, or
/// placed. Returns [`Cancelled`] when the user cancels.
async fn download_and_place(
    backend: &impl ProtonBackend,
    link: &str,
    entry: &Mod,
    root: &Path,
    staging: &Staging,
    journal: QueuedMod,
    progress: &Progress,
) -> Result<(usize, usize)> {
    let pending: Vec<_> = journal
        .files
        .iter()
        .map(|queued| queued.file.clone())
        .collect();
    let mut needed = DISK_RESERVE;
    for file in &pending {
        if !staging.has_candidate(file)? {
            needed = needed
                .checked_add(file.size_bytes)
                .context("disk space requirement overflow")?;
        }
    }
    let available =
        fs2::available_space(&staging.partial).context("checking available disk space")?;
    ensure!(
        available >= needed,
        "bundle requires {needed} bytes of free space; {available} bytes are available"
    );

    for (index, file) in pending.iter().enumerate() {
        let position = format!("({}/{})", index + 1, pending.len());
        staging
            .fetch(backend, link, file, progress, &position)
            .await?;
    }

    // Resolve every destination again before the first live write.
    for file in &pending {
        existing_regular_file(&destination(root, &file.filename, true)?)?;
    }
    staging.write_journal(journal)?;
    progress.set_detail(format!("Installing {}", entry.name));
    place(root, staging, &pending)
}

/// `.staging` keeps verified downloads under their SHA-256 so a cancelled or
/// interrupted install resumes without downloading them again.
struct Staging {
    /// Complete files, named by lowercase SHA-256.
    verified: PathBuf,
    /// Files being downloaded.
    partial: PathBuf,
    /// Journal of an install in progress.
    journal: PathBuf,
    /// Record of the installed mods.
    record: PathBuf,
}

impl Staging {
    /// Opens the staging folder under its lock and clears partial downloads. The lock is held until
    /// the returned file is dropped.
    ///
    /// # Errors
    ///
    /// Fails when another downloader holds the lock, or the folder is unsafe or cannot be created.
    fn open(root: &Path) -> Result<(Self, File)> {
        let base = root.join(".staging");
        ensure_directory(&base, true)?;
        let lock_path = base.join("client.lock");
        existing_regular_file(&lock_path)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .context("opening the mods directory lock")?;
        lock.try_lock()
            .context("another downloader is using this mods directory")?;

        let staging = Self {
            verified: base.join("verified"),
            partial: base.join("partial"),
            journal: base.join(DOWNLOAD_QUEUE_FILENAME),
            record: base.join(INSTALLED_MODS_FILENAME),
        };
        ensure_directory(&staging.verified, true)?;
        ensure_directory(&staging.partial, true)?;
        for item in fs::read_dir(&staging.partial).context("reading partial downloads")? {
            let item = item?;
            if item.file_type()?.is_file() {
                fs::remove_file(item.path())
                    .with_context(|| format!("removing partial download {:?}", item.path()))?;
            }
        }
        Ok((staging, lock))
    }

    /// Returns where a file's verified copy is kept.
    ///
    /// # Errors
    ///
    /// Fails when the hash is malformed, because it becomes a file name.
    fn verified_path(&self, file: &ManifestFile) -> Result<PathBuf> {
        ensure!(
            is_sha256(&file.sha256),
            "invalid SHA-256 for {:?}",
            file.filename
        );
        Ok(self.verified.join(file.sha256.to_ascii_lowercase()))
    }

    /// Returns whether a copy of the right size exists. Its hash is checked later.
    ///
    /// # Errors
    ///
    /// Fails when the path is unsafe.
    fn has_candidate(&self, file: &ManifestFile) -> Result<bool> {
        let path = self.verified_path(file)?;
        Ok(existing_regular_file(&path)? && fs::symlink_metadata(&path)?.len() == file.size_bytes)
    }

    /// Makes sure a file has a verified copy, downloading it if needed. `position` is its place in
    /// the list, for display.
    ///
    /// # Errors
    ///
    /// Fails when the file cannot be downloaded or saved. Returns [`Cancelled`] when the user
    /// cancels.
    async fn fetch(
        &self,
        backend: &impl ProtonBackend,
        link: &str,
        file: &ManifestFile,
        progress: &Progress,
        position: &str,
    ) -> Result<()> {
        let name = &file.filename;
        let staged = self.verified_path(file)?;
        if existing_regular_file(&staged)? {
            progress.set_detail(format!("Checking the saved copy of {name} {position}"));
            if matches_file(&staged, file)? {
                progress.add_reused(file.size_bytes);
                return Ok(());
            }
            fs::remove_file(&staged).with_context(|| format!("removing {staged:?}"))?;
        }
        fetch_verified(backend, link, file, progress, &self.partial, position)
            .await?
            .persist(&staged)
            .with_context(|| format!("saving the verified copy of {name:?}"))?;
        Ok(())
    }

    /// Writes the journal before the first file is placed.
    ///
    /// # Errors
    ///
    /// Fails when the journal cannot be saved.
    fn write_journal(&self, entry: QueuedMod) -> Result<()> {
        let queue = DownloadQueue {
            schema_version: 1,
            mods: vec![entry],
        };
        write_json(
            &self.journal,
            &serde_json::to_vec(&queue)?,
            "saving the install record",
        )
    }

    /// Deletes the files an earlier version of the mod `id` installed that this version no longer has, then
    /// records this version. `files` has to be the complete list of its files. A config the user kept (`kept_configs`) keeps its earlier recorded contents, so an uninstall
    /// still removes it only if the downloader installed it and nobody changed it.
    ///
    /// # Errors
    ///
    /// Fails when the record cannot be read or saved, or an old file cannot be deleted.
    fn record_install(
        &self,
        root: &Path,
        id: &str,
        version: &str,
        files: &[ManifestFile],
        kept_configs: &HashSet<String>,
    ) -> Result<Removal> {
        let mut record = read_installed(&self.record)?;
        let previous = record.mods.get(id).cloned();
        let current: HashSet<String> = files
            .iter()
            .map(|file| file.filename.to_lowercase())
            .collect();
        let removal = match &previous {
            Some(previous) => remove_unused(root, &record, id, &previous.files, &current)?,
            None => Removal::default(),
        };
        let files = files
            .iter()
            .map(|file| {
                let key = file.filename.to_lowercase();
                let earlier = previous.as_ref().and_then(|previous| {
                    previous
                        .files
                        .iter()
                        .find(|installed| installed.filename.to_lowercase() == key)
                });
                match earlier {
                    Some(earlier) if kept_configs.contains(&key) => InstalledFile {
                        filename: file.filename.clone(),
                        ..earlier.clone()
                    },
                    _ => InstalledFile {
                        filename: file.filename.clone(),
                        sha256: file.sha256.to_ascii_lowercase(),
                        size_bytes: file.size_bytes,
                        update_policy: file.update_policy,
                    },
                }
            })
            .collect();
        record.mods.insert(
            id.to_owned(),
            InstalledMod {
                version: version.to_owned(),
                files,
            },
        );
        write_json(
            &self.record,
            &serde_json::to_vec_pretty(&record)?,
            "saving the installed mods record",
        )?;
        Ok(removal)
    }

    /// Deletes the journal once an install is complete.
    ///
    /// # Errors
    ///
    /// Fails when the file cannot be deleted.
    fn clear_journal(&self) -> Result<()> {
        fs::remove_file(&self.journal).context("removing the install record")
    }

    /// Places the remaining verified files of an install that stopped part way, and records the mod.
    ///
    /// Returns a message and what was removed when there was one to finish. A journal from an older
    /// version lacks the complete file list, so that mod is recorded only when it is downloaded
    /// again.
    ///
    /// # Errors
    ///
    /// Fails when the journal is invalid or a file cannot be placed. The journal is then kept for
    /// another try.
    fn recover(&self, root: &Path, progress: &Progress) -> Result<Option<(String, Removal)>> {
        let Some(queue) = read_journal(&self.journal)? else {
            return Ok(None);
        };
        let mut finished = Vec::new();
        let mut removed = Removal::default();
        for entry in &queue.mods {
            progress.set_detail(format!("Finishing the interrupted install of {}", entry.id));
            let files: Vec<_> = entry
                .files
                .iter()
                .map(|queued| queued.file.clone())
                .collect();
            validate_destinations(
                files
                    .iter()
                    .map(|file| (entry.id.as_str(), file.filename.as_str())),
            )?;
            place(root, self, &files).with_context(|| {
                format!(
                    "finishing the interrupted install of {:?}; fix the problem and download again",
                    entry.id
                )
            })?;
            if let Some(in_place) = &entry.in_place {
                let kept = in_place
                    .iter()
                    .filter(|queued| queued.status == DownloadStatus::Preserved)
                    .map(|queued| queued.file.filename.to_lowercase())
                    .collect();
                let all: Vec<_> = files
                    .into_iter()
                    .chain(in_place.iter().map(|queued| queued.file.clone()))
                    .collect();
                removed.add(self.record_install(root, &entry.id, &entry.version, &all, &kept)?);
            }
            finished.push(format!("{} {}", entry.id, entry.version));
        }
        self.clear_journal()?;
        Ok(Some((
            format!(
                "Finished the interrupted install of {}",
                finished.join(", ")
            ),
            removed,
        )))
    }
}

/// Downloads `file` into a temporary file in `directory`, checking its size and SHA-256, with retries.
///
/// `position` is the file's place in the list, for display. The caller moves the file into place.
///
/// # Errors
///
/// Fails when every try failed. Returns [`Cancelled`] when the user cancels.
pub(crate) async fn fetch_verified(
    backend: &impl ProtonBackend,
    link: &str,
    file: &ManifestFile,
    progress: &Progress,
    directory: &Path,
    position: &str,
) -> Result<NamedTempFile> {
    let name = &file.filename;
    for attempt in 1..=ATTEMPTS {
        if progress.is_cancelled() {
            return Err(Cancelled.into());
        }
        progress.set_detail(if attempt == 1 {
            format!("Downloading {name} {position}")
        } else {
            format!("Downloading {name} {position} · attempt {attempt}/{ATTEMPTS}")
        });
        match download_once(backend, link, file, progress, directory).await {
            Ok(temporary) => return Ok(temporary),
            Err(_) if progress.is_cancelled() => return Err(Cancelled.into()),
            Err(error) if attempt == ATTEMPTS => {
                return Err(error.context(format!(
                    "downloading {name:?} failed after {ATTEMPTS} attempts"
                )));
            }
            Err(_) => {
                let delay = RETRY_DELAYS[attempt - 1];
                progress.set_detail(format!(
                    "Retrying {name} {position} in {} s · attempt {}/{ATTEMPTS} next",
                    delay.as_secs(),
                    attempt + 1
                ));
                wait_unless_cancelled(delay, progress).await?;
            }
        }
    }
    unreachable!("the final attempt returns")
}

/// Tries a download once. The temporary file is deleted on failure.
///
/// # Errors
///
/// Fails when the transfer fails or the size or hash is wrong.
async fn download_once(
    backend: &impl ProtonBackend,
    link: &str,
    file: &ManifestFile,
    progress: &Progress,
    directory: &Path,
) -> Result<NamedTempFile> {
    let mut staged = NamedTempFile::new_in(directory).context("creating a staged file")?;
    let (outcome, written, remaining, sha256) = {
        let mut hash = HashingWriter::new(staged.as_file_mut());
        let mut limited = LimitedWriter::new(&mut hash, file.size_bytes);
        let mut counted = ProgressWriter {
            inner: &mut limited,
            progress,
            written: 0,
        };
        let outcome = backend
            .download_file_stream(link, &file.path, &mut counted, None)
            .await
            .and_then(|()| Ok(counted.flush()?));
        let written = counted.written;
        let remaining = limited.remaining;
        (outcome, written, remaining, hash.finish())
    };
    let checked = outcome
        .with_context(|| format!("downloading {:?}", file.filename))
        .and_then(|()| {
            ensure!(remaining == 0, "incorrect size for {:?}", file.filename);
            ensure!(
                sha256.eq_ignore_ascii_case(&file.sha256),
                "SHA-256 mismatch for {:?}",
                file.filename
            );
            staged
                .as_file()
                .sync_all()
                .with_context(|| format!("syncing {:?}", file.filename))
        });
    if let Err(error) = checked {
        progress.retract(written);
        return Err(error);
    }
    Ok(staged)
}

/// Replaces `path` with `value` so a crash leaves either the old or the new file.
///
/// `action` describes the write in errors.
///
/// # Errors
///
/// Fails when the file cannot be written.
pub(crate) fn write_json(path: &Path, json: &[u8], action: &str) -> Result<()> {
    let directory = path.parent().context("expected a staging directory")?;
    let mut temporary = NamedTempFile::new_in(directory).with_context(|| action.to_owned())?;
    {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        writer.write_all(json)?;
        writer.flush()?;
    }
    temporary.as_file().sync_all()?;
    temporary.persist(path).with_context(|| action.to_owned())?;
    Ok(())
}

/// Reads the journal, or returns `None` when no install was interrupted.
///
/// # Errors
///
/// Fails when it cannot be read or has an unknown schema version.
fn read_journal(path: &Path) -> Result<Option<DownloadQueue>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("opening {path:?}")),
    };
    let queue: DownloadQueue = serde_json::from_reader(BufReader::new(file))
        .with_context(|| format!("reading the install record {path:?}"))?;
    ensure!(
        queue.schema_version == 1,
        "unsupported install record schema version {}",
        queue.schema_version
    );
    Ok(Some(queue))
}

/// Moves each verified file into place. A staged file is removed by its last
/// use, so after an interruption a missing staged file was already placed.
///
/// Returns the number of files installed and preserved.
///
/// # Errors
///
/// Fails when a path is unsafe or a file cannot be moved. A verified copy that was not used is
/// kept.
fn place(root: &Path, staging: &Staging, files: &[ManifestFile]) -> Result<(usize, usize)> {
    let mut uses: HashMap<String, usize> = HashMap::new();
    for file in files {
        *uses.entry(file.sha256.to_ascii_lowercase()).or_default() += 1;
    }
    let (mut installed, mut preserved) = (0, 0);
    for file in files {
        let staged = staging.verified_path(file)?;
        let remaining = uses
            .get_mut(&file.sha256.to_ascii_lowercase())
            .context("missing staged file count")?;
        *remaining -= 1;
        let last_use = *remaining == 0;
        if !existing_regular_file(&staged)? {
            installed += 1;
            continue;
        }
        let path = destination(root, &file.filename, true)?;
        let keep_existing = file.update_policy == UpdatePolicy::InstallIfMissing;
        if keep_existing && existing_regular_file(&path)? {
            preserved += 1;
            if last_use {
                fs::remove_file(&staged).with_context(|| format!("removing {staged:?}"))?;
            }
            continue;
        }
        let source = if last_use {
            TempPath::try_from_path(&staged)?
        } else {
            let mut copy =
                NamedTempFile::new_in(&staging.partial).context("creating a staged copy")?;
            io::copy(&mut File::open(&staged)?, copy.as_file_mut())
                .with_context(|| format!("copying {staged:?}"))?;
            copy.as_file().sync_all()?;
            copy.into_temp_path()
        };
        let outcome = if keep_existing {
            source.persist_noclobber(&path)
        } else {
            source.persist(&path)
        };
        match outcome {
            Ok(()) => installed += 1,
            Err(PathPersistError { error, path: temp })
                if keep_existing
                    && error.kind() == ErrorKind::AlreadyExists
                    && existing_regular_file(&path)? =>
            {
                temp.close().context("removing the unused staged copy")?;
                preserved += 1;
            }
            Err(PathPersistError { error, path: temp }) => {
                if last_use {
                    temp.keep()
                        .context("keeping the verified copy for the next attempt")?;
                }
                return Err(error).with_context(|| format!("installing {path:?}"));
            }
        }
    }
    Ok((installed, preserved))
}

/// Returns whether a file has the contents the catalog lists.
///
/// # Errors
///
/// Fails when the file cannot be read.
pub(crate) fn matches_file(path: &Path, file: &ManifestFile) -> Result<bool> {
    matches_contents(path, &file.sha256, file.size_bytes)
}

/// Returns whether a file has this size and SHA-256. The size is compared first, which avoids most
/// hashing.
///
/// # Errors
///
/// Fails when the file cannot be read.
pub(crate) fn matches_contents(
    path: &Path,
    expected_sha256: &str,
    expected_size: u64,
) -> Result<bool> {
    if fs::symlink_metadata(path)?.len() != expected_size {
        return Ok(false);
    }
    let (sha256, size) =
        hash_reader(File::open(path).with_context(|| format!("opening {path:?}"))?)
            .with_context(|| format!("hashing {path:?}"))?;
    Ok(size == expected_size && sha256.eq_ignore_ascii_case(expected_sha256))
}

/// Waits, checking for cancellation five times a second.
///
/// # Errors
///
/// Returns [`Cancelled`] when the user cancels.
async fn wait_unless_cancelled(delay: Duration, progress: &Progress) -> Result<()> {
    let deadline = Instant::now() + delay;
    loop {
        if progress.is_cancelled() {
            return Err(Cancelled.into());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        tokio::time::sleep(left.min(Duration::from_millis(200))).await;
    }
}

/// A writer that reports progress and stops when the user cancels.
struct ProgressWriter<'a, W> {
    /// Destination of the bytes.
    inner: W,
    /// Progress to update.
    progress: &'a Progress,
    /// Bytes written so far.
    written: u64,
}

impl<W: Write> Write for ProgressWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.progress.is_cancelled() {
            return Err(io::Error::other("download cancelled"));
        }
        let written = self.inner.write(bytes)?;
        self.written += written as u64;
        self.progress.add_transferred(written as u64);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Returns the path of a catalog file below `root`. With `create`, missing folders are created.
/// `filename` must already be validated.
///
/// # Errors
///
/// Fails when a folder on the way is a link or not a folder, or cannot be created.
pub(crate) fn destination(root: &Path, filename: &str, create: bool) -> Result<PathBuf> {
    let mut components = filename.split('/').peekable();
    let mut path = root.to_owned();
    while let Some(component) = components.next() {
        path.push(component);
        if components.peek().is_some() {
            ensure_directory(&path, create)?;
        }
    }
    Ok(path)
}

/// Checks that a path is a real folder, and with `create` creates it if missing. A missing folder
/// is otherwise fine.
///
/// # Errors
///
/// Fails when the path is a link or not a folder, or cannot be created.
pub(crate) fn ensure_directory(path: &Path, create: bool) -> Result<()> {
    let mut metadata = metadata(path)?;
    if metadata.is_none() && create {
        match fs::create_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error).with_context(|| format!("creating {path:?}")),
        }
        metadata = Some(fs::symlink_metadata(path)?);
    }
    if let Some(metadata) = metadata {
        ensure!(
            metadata.is_dir() && !is_redirect(&metadata),
            "unsafe destination directory {path:?}"
        );
    }
    Ok(())
}

/// Returns whether a regular file exists at a path.
///
/// # Errors
///
/// Fails when something else is there, including a link.
pub(crate) fn existing_regular_file(path: &Path) -> Result<bool> {
    if let Some(metadata) = metadata(path)? {
        ensure!(
            metadata.is_file() && !is_redirect(&metadata),
            "unsafe destination file {path:?}"
        );
        return Ok(true);
    }
    Ok(false)
}

/// Returns a path's metadata without following links, or `None` when nothing is there.
///
/// # Errors
///
/// Fails when the path cannot be checked.
fn metadata(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("checking {path:?}")),
    }
}

/// Returns whether a path leads elsewhere: a reparse point such as a junction on Windows, or a
/// symbolic link.
fn is_redirect(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        /// Win32 flag for junctions, symbolic links, and other redirected paths.
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// A writer that refuses to pass a size limit.
struct LimitedWriter<W> {
    /// Destination of the bytes.
    inner: W,
    /// Bytes that may still be written.
    remaining: u64,
}

impl<W> LimitedWriter<W> {
    /// Allows `remaining` bytes.
    fn new(inner: W, remaining: u64) -> Self {
        Self { inner, remaining }
    }
}

impl<W: Write> Write for LimitedWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > self.remaining {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "download exceeded its size limit",
            ));
        }
        let written = self.inner.write(bytes)?;
        self.remaining -= written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, collections::BTreeMap, sync::Arc};

    use anyhow::bail;
    use brahmin_core::{
        backend::{RateLimiter, RemoteEntry},
        client_state::InstallState,
        integrity::hash_reader,
        manifest::ManifestFile,
    };

    use super::*;

    /// An in-memory share that can fail or cancel a download.
    #[derive(Default)]
    struct FakeDrive {
        /// Contents by share path.
        files: BTreeMap<String, Vec<u8>>,
        /// Number of downloads that still have to fail, by path.
        failures: RefCell<BTreeMap<String, usize>>,
        /// Downloaded paths, in order.
        downloads: RefCell<Vec<String>>,
        /// Path whose download triggers a cancel.
        cancel_on: Option<(String, Arc<Progress>)>,
    }

    impl ProtonBackend for FakeDrive {
        async fn list_shared_folder(&self, _: &str) -> Result<Vec<RemoteEntry>> {
            Ok(Vec::new())
        }

        async fn download_file_stream(
            &self,
            _: &str,
            path: &str,
            writer: &mut dyn Write,
            _: Option<&mut RateLimiter<'_>>,
        ) -> Result<()> {
            self.downloads.borrow_mut().push(path.to_owned());
            if let Some((target, progress)) = &self.cancel_on
                && target == path
            {
                progress.cancel();
            }
            let bytes = self.files.get(path).ok_or(SharedPathNotFound)?;
            if let Some(remaining) = self.failures.borrow_mut().get_mut(path)
                && *remaining > 0
            {
                *remaining -= 1;
                writer.write_all(&bytes[..bytes.len() / 2])?;
                bail!("simulated network failure");
            }
            writer.write_all(bytes)?;
            Ok(())
        }
    }

    /// A share without a catalog may be a pack share, so the error names the pack installer.
    #[tokio::test]
    async fn missing_catalog_points_pack_users_to_the_pack_installer() {
        let drive = FakeDrive::default();
        let error = load_manifest(&drive, "fixture").await.unwrap_err();
        assert!(error.is::<SharedPathNotFound>());
        assert!(error.to_string().contains(MANIFEST_FILENAME));
        assert!(error.to_string().contains("open its pack installer"));
    }

    /// Builds a mod and a share from names, contents, and update policies.
    fn bundle_of(contents: &[(&str, &[u8], UpdatePolicy)]) -> Result<(Mod, FakeDrive)> {
        let mut drive = FakeDrive::default();
        let mut files = Vec::new();
        for &(filename, payload, update_policy) in contents {
            let path = format!("mods/{filename}");
            let (sha256, size_bytes) = hash_reader(payload)?;
            drive.files.insert(path.clone(), payload.to_vec());
            files.push(ManifestFile {
                filename: filename.to_owned(),
                path,
                sha256,
                size_bytes,
                update_policy,
            });
        }
        Ok((
            Mod {
                id: "sample".to_owned(),
                name: "Sample".to_owned(),
                version: "1".to_owned(),
                nexus_url: None,
                nsfw: false,
                presets: Vec::new(),
                requires: Vec::new(),
                files,
            },
            drive,
        ))
    }

    /// Builds a mod with one archive and one config.
    fn bundle() -> Result<(Mod, FakeDrive)> {
        bundle_of(&[
            ("sample.ba2", b"archive", UpdatePolicy::Overwrite),
            (
                "Configs/sample.ini",
                b"[sample]",
                UpdatePolicy::InstallIfMissing,
            ),
        ])
    }

    /// Counts the kept copies.
    fn staged_count(root: &Path) -> Result<usize> {
        Ok(fs::read_dir(root.join(".staging/verified"))?.count())
    }

    /// One file that never verifies keeps every other file of the mod from being installed.
    #[tokio::test]
    async fn a_bad_file_leaves_the_entire_bundle_uninstalled() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::write(root.path().join("sample.ba2"), b"old archive")?;
        let (entry, mut drive) = bundle()?;
        drive
            .files
            .insert("mods/Configs/sample.ini".to_owned(), b"[broken]".to_vec());
        let error = install(&drive, "viewer", &entry, root.path(), &Progress::default())
            .await
            .err()
            .context("expected an invalid bundle")?;
        assert!(format!("{error:#}").contains("SHA-256 mismatch"));
        assert_eq!(drive.downloads.borrow().len(), 1 + ATTEMPTS);
        assert_eq!(fs::read(root.path().join("sample.ba2"))?, b"old archive");
        assert!(!root.path().join("Configs").exists());
        Ok(())
    }

    /// Files in subfolders install, edited configs stay, and staging ends up empty.
    #[tokio::test]
    async fn installs_nested_files_and_preserves_user_edits() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (entry, drive) = bundle()?;
        let first = install(&drive, "viewer", &entry, root.path(), &Progress::default()).await?;
        assert_eq!(first.installed, 2);
        fs::write(root.path().join("Configs/sample.ini"), b"[edited]")?;
        let result = install(&drive, "viewer", &entry, root.path(), &Progress::default()).await?;
        assert_eq!(result.installed, 0);
        assert_eq!(result.unchanged, 1);
        assert_eq!(result.preserved, 1);
        assert_eq!(drive.downloads.borrow().len(), 2);
        assert_eq!(fs::read(root.path().join("sample.ba2"))?, b"archive");
        assert_eq!(
            fs::read(root.path().join("Configs/sample.ini"))?,
            b"[edited]"
        );
        assert_eq!(staged_count(root.path())?, 0);
        assert!(
            !root
                .path()
                .join(".staging")
                .join(DOWNLOAD_QUEUE_FILENAME)
                .exists()
        );
        Ok(())
    }

    /// Failed tries are retried and do not inflate the progress.
    #[tokio::test]
    async fn retries_a_failed_transfer_and_counts_only_kept_bytes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (entry, drive) = bundle()?;
        drive
            .failures
            .borrow_mut()
            .insert("mods/sample.ba2".into(), ATTEMPTS - 1);
        let progress = Progress::default();
        let result = install(&drive, "viewer", &entry, root.path(), &progress).await?;
        assert_eq!(result.installed, 2);
        assert_eq!(drive.downloads.borrow().len(), ATTEMPTS + 1);
        let total = progress.total.load(Ordering::Relaxed);
        assert_eq!(total, (b"archive".len() + b"[sample]".len()) as u64);
        assert_eq!(progress.done.load(Ordering::Relaxed), total);
        Ok(())
    }

    /// A cancelled download keeps its finished files, and the next one downloads only the rest.
    #[tokio::test]
    async fn cancelling_keeps_verified_files_for_the_next_download() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::write(root.path().join("sample.ba2"), b"old archive")?;
        let (entry, mut drive) = bundle()?;
        let progress = Arc::new(Progress::default());
        drive.cancel_on = Some(("mods/Configs/sample.ini".into(), Arc::clone(&progress)));
        let error = install(&drive, "viewer", &entry, root.path(), &progress)
            .await
            .err()
            .context("expected a cancelled download")?;
        assert!(error.downcast_ref::<Cancelled>().is_some());
        assert_eq!(fs::read(root.path().join("sample.ba2"))?, b"old archive");
        assert_eq!(staged_count(root.path())?, 1);

        drive.cancel_on = None;
        drive.downloads.borrow_mut().clear();
        let progress = Progress::default();
        let result = install(&drive, "viewer", &entry, root.path(), &progress).await?;
        assert_eq!(result.installed, 2);
        assert_eq!(*drive.downloads.borrow(), ["mods/Configs/sample.ini"]);
        assert_eq!(fs::read(root.path().join("sample.ba2"))?, b"archive");
        assert_eq!(staged_count(root.path())?, 0);
        Ok(())
    }

    /// Builds the journal that versions before 0.37.5 wrote, with every file still to place.
    fn legacy_journal(entry: &Mod) -> QueuedMod {
        QueuedMod {
            id: entry.id.clone(),
            version: entry.version.clone(),
            files: entry
                .files
                .iter()
                .map(|file| queued(file, DownloadStatus::Verified))
                .collect(),
            in_place: None,
        }
    }

    /// An install interrupted between two files is finished from local copies.
    #[tokio::test]
    async fn finishes_an_interrupted_install_without_downloading() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (entry, drive) = bundle()?;
        let canonical = root.path().canonicalize()?;
        {
            let (staging, _lock) = Staging::open(&canonical)?;
            staging.write_journal(legacy_journal(&entry))?;
            fs::write(canonical.join("sample.ba2"), b"archive")?;
            fs::write(staging.verified_path(&entry.files[1])?, b"[sample]")?;
        }
        assert_eq!(interrupted_install(&canonical)?.as_deref(), Some("sample"));
        let empty = FakeDrive::default();
        let result = install(&empty, "viewer", &entry, root.path(), &Progress::default()).await?;
        assert!(result.recovered.is_some());
        assert_eq!(result.unchanged, 1);
        assert_eq!(result.preserved, 1);
        assert!(empty.downloads.borrow().is_empty());
        assert_eq!(fs::read(canonical.join("Configs/sample.ini"))?, b"[sample]");
        assert_eq!(interrupted_install(&canonical)?, None);
        assert_eq!(staged_count(&canonical)?, 0);
        drop(drive);
        Ok(())
    }

    /// An interrupted update that another mod's download finishes is recorded in full: files the
    /// update dropped go, and the mod can be uninstalled.
    #[tokio::test]
    async fn records_an_interrupted_install_finished_by_another_mod() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (mut entry, drive) = bundle_of(&[
            ("same.ba2", b"same", UpdatePolicy::Overwrite),
            ("sample.ini", b"[stock]", UpdatePolicy::InstallIfMissing),
            ("old.ba2", b"old", UpdatePolicy::Overwrite),
            ("new.ba2", b"new", UpdatePolicy::Overwrite),
        ])?;
        let added = entry.files.pop().context("missing new file")?;
        install(&drive, "viewer", &entry, root.path(), &Progress::default()).await?;
        entry.version = "2".into();
        entry.files.pop();
        let canonical = root.path().canonicalize()?;
        {
            let (staging, _lock) = Staging::open(&canonical)?;
            fs::write(staging.verified_path(&added)?, b"new")?;
            staging.write_journal(QueuedMod {
                id: entry.id.clone(),
                version: entry.version.clone(),
                files: vec![queued(&added, DownloadStatus::Verified)],
                in_place: Some(vec![
                    queued(&entry.files[0], DownloadStatus::Verified),
                    queued(&entry.files[1], DownloadStatus::Preserved),
                ]),
            })?;
        }
        entry.files.push(added);

        let (mut other, drive) = bundle_of(&[("other.ba2", b"other", UpdatePolicy::Overwrite)])?;
        other.id = "other".into();
        let result = install(&drive, "viewer", &other, root.path(), &Progress::default()).await?;
        assert!(result.recovered.is_some());
        assert_eq!(result.removed.deleted, 1);
        assert!(!canonical.join("old.ba2").exists());
        let record = installed_mods(&canonical)?;
        assert_eq!(record.state(&entry), InstallState::Installed);
        assert_eq!(record.state(&other), InstallState::Installed);
        uninstall(&canonical, &["sample".into()])?;
        assert!(!canonical.join("new.ba2").exists() && !canonical.join("sample.ini").exists());
        Ok(())
    }

    /// One payload used by two files is downloaded once and placed twice.
    #[tokio::test]
    async fn installs_identical_files_at_several_destinations() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (entry, drive) = bundle_of(&[
            ("first.ini", b"[same]", UpdatePolicy::Overwrite),
            ("Nested/second.ini", b"[same]", UpdatePolicy::Overwrite),
        ])?;
        let result = install(&drive, "viewer", &entry, root.path(), &Progress::default()).await?;
        assert_eq!(result.installed, 2);
        assert_eq!(fs::read(root.path().join("first.ini"))?, b"[same]");
        assert_eq!(fs::read(root.path().join("Nested/second.ini"))?, b"[same]");
        assert_eq!(staged_count(root.path())?, 0);
        Ok(())
    }

    /// Kept copies can be counted and cleared, except while the journal needs them.
    #[tokio::test]
    async fn clears_kept_downloads_unless_an_install_needs_them() -> Result<()> {
        let root = tempfile::tempdir()?;
        assert_eq!(kept_downloads(root.path())?, KeptDownloads::default());
        assert_eq!(clear_kept_downloads(root.path())?, KeptDownloads::default());
        assert!(!root.path().join(".staging").exists());

        let (entry, mut drive) = bundle()?;
        let progress = Arc::new(Progress::default());
        drive.cancel_on = Some(("mods/Configs/sample.ini".into(), Arc::clone(&progress)));
        assert!(
            install(&drive, "viewer", &entry, root.path(), &progress)
                .await
                .is_err()
        );
        let kept = KeptDownloads {
            files: 1,
            bytes: b"archive".len() as u64,
        };
        assert_eq!(kept_downloads(root.path())?, kept);

        let canonical = root.path().canonicalize()?;
        {
            let (staging, _lock) = Staging::open(&canonical)?;
            staging.write_journal(legacy_journal(&entry))?;
        }
        let error = clear_kept_downloads(root.path())
            .err()
            .context("expected the install record to block clearing")?;
        assert!(error.to_string().contains("interrupted install"));
        assert_eq!(kept_downloads(root.path())?, kept);

        fs::remove_file(canonical.join(".staging").join(DOWNLOAD_QUEUE_FILENAME))?;
        assert_eq!(clear_kept_downloads(root.path())?, kept);
        assert_eq!(kept_downloads(root.path())?, KeptDownloads::default());
        Ok(())
    }

    /// An update deletes files the new version dropped, unless the user changed them or another mod
    /// has them.
    #[tokio::test]
    async fn an_update_removes_dropped_files_unless_changed_or_shared() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (mut entry, mut drive) = bundle_of(&[
            ("old.ba2", b"old", UpdatePolicy::Overwrite),
            ("edited.ba2", b"edited", UpdatePolicy::Overwrite),
            ("shared.ba2", b"shared", UpdatePolicy::Overwrite),
            ("Keep.ba2", b"keep", UpdatePolicy::Overwrite),
        ])?;
        install(&drive, "viewer", &entry, root.path(), &Progress::default()).await?;
        let canonical = root.path().canonicalize()?;
        let mut record = installed_mods(&canonical)?;
        assert_eq!(record.mods["sample"].files.len(), 4);
        let mut other = record.mods["sample"].clone();
        other.files.retain(|file| file.filename == "shared.ba2");
        record.mods.insert("other".into(), other);
        fs::write(
            canonical.join(".staging").join(INSTALLED_MODS_FILENAME),
            serde_json::to_vec(&record)?,
        )?;
        fs::write(canonical.join("edited.ba2"), b"changed by the user")?;

        let (sha256, size_bytes) = hash_reader(&b"new"[..])?;
        drive.files.insert("mods/new.ba2".into(), b"new".to_vec());
        entry.version = "2".into();
        entry.files.retain(|file| file.filename == "Keep.ba2");
        entry.files.push(ManifestFile {
            filename: "new.ba2".into(),
            path: "mods/new.ba2".into(),
            sha256,
            size_bytes,
            update_policy: UpdatePolicy::Overwrite,
        });
        let result = install(&drive, "viewer", &entry, root.path(), &Progress::default()).await?;
        assert_eq!(result.installed, 1);
        assert_eq!(
            result.removed,
            Removal {
                deleted: 1,
                kept: 1
            }
        );
        assert!(!canonical.join("old.ba2").exists());
        assert_eq!(
            fs::read(canonical.join("edited.ba2"))?,
            b"changed by the user"
        );
        assert_eq!(fs::read(canonical.join("shared.ba2"))?, b"shared");
        assert!(canonical.join("Keep.ba2").exists());
        let record = installed_mods(&canonical)?;
        assert_eq!(record.mods["sample"].version, "2");
        assert_eq!(record.state(&entry), InstallState::Installed);
        Ok(())
    }

    /// Uninstalling keeps a changed config and removes the mod from the record.
    #[tokio::test]
    async fn uninstall_keeps_changed_configs_and_forgets_the_mod() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (entry, drive) = bundle()?;
        install(&drive, "viewer", &entry, root.path(), &Progress::default()).await?;
        fs::write(root.path().join("Configs/sample.ini"), b"[edited]")?;
        let result = uninstall(root.path(), &["sample".into()])?;
        assert_eq!(
            result.removed,
            Removal {
                deleted: 1,
                kept: 1
            }
        );
        assert!(!root.path().join("sample.ba2").exists());
        assert_eq!(
            fs::read(root.path().join("Configs/sample.ini"))?,
            b"[edited]"
        );
        assert!(installed_mods(root.path())?.mods.is_empty());
        assert!(uninstall(root.path(), &["sample".into()]).is_err());
        Ok(())
    }

    /// An unedited config left in place by an update is still deleted when the mod is uninstalled.
    #[tokio::test]
    async fn a_kept_config_keeps_its_installed_contents_in_the_record() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (mut entry, mut drive) = bundle()?;
        install(&drive, "viewer", &entry, root.path(), &Progress::default()).await?;
        let (sha256, size_bytes) = hash_reader(&b"[stock 2]"[..])?;
        drive
            .files
            .insert("mods/Configs/sample.ini".into(), b"[stock 2]".to_vec());
        entry.files[1].sha256 = sha256;
        entry.files[1].size_bytes = size_bytes;
        let result = install(&drive, "viewer", &entry, root.path(), &Progress::default()).await?;
        assert_eq!(result.preserved, 1);
        let removed = uninstall(root.path(), &["sample".into()])?;
        assert_eq!(
            removed.removed,
            Removal {
                deleted: 2,
                kept: 0
            }
        );
        assert!(!root.path().join("Configs/sample.ini").exists());
        Ok(())
    }

    /// Uninstalling is refused until an interrupted install is finished.
    #[tokio::test]
    async fn uninstall_waits_for_an_interrupted_install() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (entry, drive) = bundle()?;
        install(&drive, "viewer", &entry, root.path(), &Progress::default()).await?;
        let canonical = root.path().canonicalize()?;
        {
            let (staging, _lock) = Staging::open(&canonical)?;
            staging.write_journal(legacy_journal(&entry))?;
        }
        let error = uninstall(root.path(), &["sample".into()])
            .err()
            .context("expected the install record to block uninstalling")?;
        assert!(error.to_string().contains("interrupted install"));
        assert!(canonical.join("sample.ba2").exists());
        Ok(())
    }

    /// A symbolic link inside the mods folder cannot redirect an install elsewhere.
    #[cfg(unix)]
    #[tokio::test]
    async fn rejects_redirected_destination_directories() -> Result<()> {
        let root = tempfile::tempdir()?;
        let outside = tempfile::tempdir()?;
        let (entry, drive) = bundle()?;
        std::os::unix::fs::symlink(outside.path(), root.path().join("Configs"))?;
        assert!(
            install(&drive, "viewer", &entry, root.path(), &Progress::default())
                .await
                .is_err()
        );
        assert!(!outside.path().join("sample.ini").exists());
        assert!(!root.path().join("sample.ba2").exists());
        Ok(())
    }
}
