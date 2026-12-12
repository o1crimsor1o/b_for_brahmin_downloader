//! Transactional installation of an already verified curated pack.
//!
//! An operation works in this order:
//!
//! 1. Payloads are copied to `.brahmin-pack/payloads` in the game folder and verified.
//! 2. The planned change is saved to `.brahmin-pack/state.json` as pending.
//! 3. Files are placed or deleted one at a time.
//! 4. The state is saved again without the pending change.
//!
//! If step 3 is interrupted, the next operation moves every file back before doing anything else.
//! If it fails, the files are moved back at once. A file that matches neither the old nor the new
//! contents belongs to the player and is never overwritten.
//!
//! The payloads of the installed pack and of the one undo goes back to stay in the store. Older
//! ones are deleted after each change.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    integrity::{HashingWriter, hash_reader, is_sha256},
    pack::{ArchiveLists, InstallRoot, PackFile, PackManifest},
};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::download::{destination, ensure_directory, existing_regular_file, write_json};

/// Folder for the installer's own data, inside the game folder.
const STATE_DIR: &str = ".brahmin-pack";
/// Largest unused file that cleanup leaves in the store, in bytes. Earlier versions did not record
/// which files are backups of a player's configs, and those are small.
const SMALL_FILE_BYTES: u64 = 1024 * 1024;

/// Contents of `state.json`.
#[derive(Default, Serialize, Deserialize)]
struct Record {
    /// Documents folder the pack was installed with. Later operations have to use the same one.
    documents: Option<PathBuf>,
    /// Every archive this installer ever listed, so old ones can be removed from the INI.
    #[serde(default)]
    known_archives: ArchiveLists,
    /// Hashes of the edited configs that were backed up. Cleanup never deletes them.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    config_backups: BTreeSet<String>,
    /// The installed pack.
    current: Option<PackManifest>,
    /// The pack to go back to on undo. `None` means removing the pack.
    undo: Option<PackManifest>,
    /// An operation that did not finish.
    pending: Option<Transaction>,
}

/// Install folder and uppercase path, because Windows ignores letter case.
type DestinationKey = (InstallRoot, String);

/// A change in progress.
#[derive(Default, Serialize, Deserialize)]
struct Transaction {
    /// The pack being installed, or `None` when it is being removed.
    next: Option<PackManifest>,
    /// The current pack with edited configs in place of the original ones, when those were backed
    /// up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    backed_up_previous: Option<PackManifest>,
    /// Configs to leave alone.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    kept: BTreeSet<DestinationKey>,
}

/// Edited configs an update would replace. Returned as an error so that the user can decide.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigReview {
    /// Hash of the new manifest, so an approval is valid for one update only.
    manifest_hash: String,
    /// The configs as they are now.
    pub files: Vec<PackFile>,
}

impl std::fmt::Display for ConfigReview {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Review your edited configs before applying the update.")
    }
}

impl std::error::Error for ConfigReview {}

/// What to do with configs the player edited.
#[cfg_attr(not(any(feature = "gui", test)), allow(dead_code))]
pub enum ConfigPolicy {
    /// Leave them as they are.
    Keep,
    /// Return a [`ConfigReview`] if the pack has new versions of them.
    Review,
    /// Back them up and replace them, if this review is still accurate.
    Replace(ConfigReview),
}

/// What installing a pack would change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallPreview {
    /// Version that is installed now.
    pub installed: Option<String>,
    /// Version to install.
    pub incoming: String,
    /// Whether the pack is installed and all its files exist.
    pub up_to_date: bool,
    /// Files that would be deleted.
    pub removals: Vec<String>,
    /// Files in the way. The pack cannot be installed while there are any.
    pub conflicts: Vec<String>,
    /// Bytes of edited configs that a replacement would back up.
    pub backup_bytes: u64,
    /// Hash of the folders, both manifests, and the local files. Any change makes the preview
    /// outdated.
    fingerprint: String,
    /// Free bytes needed for installing in the game and Documents folders.
    required_space: [u64; 2],
}

impl InstallPreview {
    /// Checks for enough space to download and install, adding up needs on the same drive.
    /// `download` is in bytes.
    ///
    /// # Errors
    ///
    /// Fails when a drive is too full.
    pub fn check_download_space(
        &self,
        game: &Path,
        documents: &Path,
        cache: &Path,
        download: u64,
    ) -> Result<()> {
        check_volumes([
            (game, self.required_space[0], "game drive"),
            (documents, self.required_space[1], "Documents drive"),
            (cache, download, "download cache drive"),
        ])
    }
}

/// An operation on the installed pack.
pub enum Action<'a> {
    /// Reports what an install would change.
    Preview {
        /// Pack to install.
        manifest: &'a PackManifest,
        /// Receives the result.
        output: std::sync::mpsc::Sender<InstallPreview>,
    },
    /// Installs or updates a pack.
    Apply {
        /// Pack to install.
        manifest: &'a PackManifest,
        /// Folder with the downloaded payloads.
        cache: &'a Path,
        /// What to do with edited configs.
        configs: ConfigPolicy,
        /// Preview the user approved, if any.
        reviewed: Option<&'a InstallPreview>,
    },
    /// Goes back to the state before the last install. When that state had a pack, running it again undoes the undo.
    Undo,
    /// Works on the archive settings in the game's INI.
    Config(crate::pack_config::Action),
}

/// Whether the game has to be closed before files change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunningGameCheck {
    /// Refuse while the game is running.
    #[default]
    RequireClosed,
    /// Do not look. For players whose other copy of the game is running.
    #[cfg(any(feature = "gui", test))]
    Ignore,
}

impl RunningGameCheck {
    /// Checks that the game is closed, if required.
    ///
    /// # Errors
    ///
    /// Fails when the game is running or that cannot be determined.
    pub fn enforce(self) -> Result<()> {
        self.enforce_with(check_game_closed)
    }

    /// Applies the setting to any check.
    ///
    /// # Errors
    ///
    /// Returns the error from `check`.
    fn enforce_with(self, check: impl FnOnce() -> Result<()>) -> Result<()> {
        match self {
            Self::RequireClosed => check(),
            #[cfg(any(feature = "gui", test))]
            Self::Ignore => Ok(()),
        }
    }
}

/// Runs an operation with the game closed.
///
/// # Errors
///
/// Fails for the same reasons as [`run_with_game_check`].
pub fn run(game: &Path, documents: &Path, action: Action<'_>) -> Result<()> {
    run_with_game_check(game, documents, action, RunningGameCheck::RequireClosed)
}

/// Runs an operation, after recovering from an interrupted one.
///
/// # Errors
///
/// Fails when the folders are unsuitable or differ from the earlier ones, another operation or the
/// game is running, recovery fails, or the operation cannot be completed. Returns [`ConfigReview`]
/// when edited configs need a decision.
pub fn run_with_game_check(
    game: &Path,
    documents: &Path,
    action: Action<'_>,
    running_game: RunningGameCheck,
) -> Result<()> {
    let game = game.canonicalize().context("opening the game directory")?;
    let documents = documents
        .canonicalize()
        .context("opening the Fallout 76 Documents directory")?;
    ensure!(
        game.is_dir() && documents.is_dir(),
        "select existing game and Documents directories"
    );
    ensure!(
        !game.starts_with(&documents) && !documents.starts_with(&game),
        "game and Documents directories must be separate"
    );
    let state = game.join(STATE_DIR);
    ensure_directory(&state, true)?;
    let lock_path = state.join("install.lock");
    existing_regular_file(&lock_path)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    fs2::FileExt::try_lock_exclusive(&lock).context("a pack operation is already running")?;
    let store = state.join("payloads");
    ensure_directory(&store, true)?;
    let record_path = state.join("state.json");
    let mut record: Record = if existing_regular_file(&record_path)? {
        serde_json::from_reader(File::open(&record_path)?)?
    } else {
        Record::default()
    };
    ensure!(
        record
            .documents
            .as_ref()
            .is_none_or(|previous| previous == &documents),
        "use the same Fallout 76 Documents directory as the existing pack"
    );
    record.documents = Some(documents.clone());
    let roots = [&game, &documents];
    for manifest in record.current.iter().chain(&record.undo).chain(
        record
            .pending
            .iter()
            .flat_map(|pending| pending.next.iter().chain(&pending.backed_up_previous)),
    ) {
        validate(manifest)?;
    }
    if record.pending.is_some() || !matches!(&action, Action::Config(_)) {
        running_game.enforce()?;
    }
    if let Some(pending) = &record.pending {
        reconcile(
            roots,
            &store,
            pending.next.as_ref(),
            pending
                .backed_up_previous
                .as_ref()
                .or(record.current.as_ref()),
            &pending.kept,
        )
        .context("recovering the interrupted pack operation")?;
        record.pending = None;
        save(&record_path, &record)?;
    }

    if let Action::Config(action) = action {
        ensure!(
            existing_regular_file(&record_path)?,
            "install a pack before configuring it"
        );
        if let Some(previous) = &record.undo {
            remember_archives(&mut record.known_archives, &previous.archives);
        }
        return crate::pack_config::run(
            &documents,
            crate::storefront::identify(&game)
                .map_or("Fallout76Custom.ini", |game| game.storefront.config_name()),
            &record.known_archives,
            record.current.as_ref().map(|pack| &pack.archives),
            action,
        );
    }

    if let Action::Preview { manifest, output } = action {
        output.send(inspect(roots, &store, record.current.as_ref(), manifest)?)?;
        return Ok(());
    }

    let (next, configs) = match action {
        Action::Apply {
            manifest,
            cache,
            configs,
            reviewed,
        } => {
            validate(manifest)?;
            ensure!(
                record
                    .current
                    .as_ref()
                    .is_none_or(|old| old.pack_id == manifest.pack_id),
                "a different pack is already installed"
            );
            if let Some(reviewed) = reviewed {
                let actual = inspect(roots, &store, record.current.as_ref(), manifest)?;
                ensure!(
                    &actual == reviewed,
                    "The pack or local files changed. Check the current pack again."
                );
            }
            if record.current.as_ref() == Some(manifest)
                && manifest.files.iter().try_fold(true, |present, file| {
                    Ok::<_, anyhow::Error>(
                        present && existing_regular_file(&target(roots, file, false)?)?,
                    )
                })?
            {
                return Ok(());
            }
            check_install_space(roots, &store, manifest)?;
            for file in &manifest.files {
                let staged = store.join(&file.sha256);
                if !matches(&staged, file)? {
                    copy_verified(&cache.join(&file.sha256), &staged, file)?;
                }
            }
            (Some(manifest.clone()), configs)
        }
        Action::Undo => {
            ensure!(
                record.current.is_some(),
                "there is no installed pack to undo"
            );
            (record.undo.clone(), ConfigPolicy::Keep)
        }
        Action::Config(_) | Action::Preview { .. } => {
            unreachable!("read-only actions handled above")
        }
    };
    let (kept, backed_up_previous) = preflight(
        roots,
        &store,
        record.current.as_ref(),
        next.as_ref(),
        configs,
    )?;
    running_game.enforce()?;
    record.pending = Some(Transaction {
        next,
        backed_up_previous,
        kept,
    });
    save(&record_path, &record)?;
    let pending = record.pending.as_ref().expect("saved pending transaction");
    let previous = pending
        .backed_up_previous
        .as_ref()
        .or(record.current.as_ref());
    let next = pending.next.as_ref();
    if let Err(error) = reconcile(roots, &store, previous, next, &pending.kept) {
        reconcile(roots, &store, next, previous, &pending.kept).with_context(|| {
            format!("pack apply failed and recovery needs attention: {error:#}")
        })?;
        record.pending = None;
        save(&record_path, &record)?;
        return Err(error);
    }
    let pending = record
        .pending
        .take()
        .expect("completed pending transaction");
    let next = pending.next;
    for pack in record.current.iter().chain(&next) {
        remember_archives(&mut record.known_archives, &pack.archives);
    }
    let previous = std::mem::replace(&mut record.current, next);
    if let Some(snapshot) = &pending.backed_up_previous {
        let published: BTreeSet<_> = previous
            .iter()
            .flat_map(|pack| &pack.files)
            .map(|file| &file.sha256)
            .collect();
        record.config_backups.extend(
            snapshot
                .files
                .iter()
                .filter(|file| !published.contains(&file.sha256))
                .map(|file| file.sha256.clone()),
        );
    }
    record.undo = pending.backed_up_previous.or(previous);
    save(&record_path, &record)?;

    let used: BTreeSet<_> = record
        .current
        .iter()
        .chain(&record.undo)
        .flat_map(|pack| &pack.files)
        .map(|file| &file.sha256)
        .chain(&record.config_backups)
        .collect();
    remove_payloads(&store, |name, size| {
        size <= SMALL_FILE_BYTES || used.iter().any(|hash| hash.eq_ignore_ascii_case(name))
    });
    Ok(())
}

/// Returns the folder where the installer keeps payloads for undo and repair.
pub(crate) fn payload_store(game: &Path) -> PathBuf {
    game.join(STATE_DIR).join("payloads")
}

/// Deletes the payloads in a folder that `keep` refuses, given their hash and size, and what is
/// left of downloads that were cut off.
///
/// Call it while holding the folder's lock. The operation before it has already succeeded, so a
/// file that cannot be deleted is only reported and is tried again next time.
pub(crate) fn remove_payloads(folder: &Path, keep: impl Fn(&str, u64) -> bool) {
    let result = (|| -> Result<()> {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let metadata = entry.metadata()?;
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|_| metadata.is_file()) else {
                continue;
            };
            // `tempfile` gives unfinished files this prefix.
            if name.starts_with(".tmp") || (is_sha256(name) && !keep(name, metadata.len())) {
                fs::remove_file(entry.path())
                    .with_context(|| format!("removing {:?}", entry.path()))?;
            }
        }
        Ok(())
    })();
    if let Err(error) = result {
        eprintln!("Could not delete old pack downloads: {error:#}");
    }
}

/// Returns which optional mods of `incoming` are part of the installed pack.
///
/// Commands without a list of choices use this, so that they keep what the player chose in the
/// window.
///
/// # Errors
///
/// Fails when the game folder or the installer's record cannot be read.
pub(crate) fn installed_options(game: &Path, incoming: &PackManifest) -> Result<BTreeSet<String>> {
    let path = game.join(STATE_DIR).join("state.json");
    if !path.try_exists()? || !existing_regular_file(&path)? {
        return Ok(BTreeSet::new());
    }
    let record: Record = serde_json::from_reader(File::open(&path)?)
        .context("reading the installed pack's record")?;
    let Some(current) = record
        .current
        .filter(|current| current.pack_id == incoming.pack_id)
    else {
        return Ok(BTreeSet::new());
    };
    let installed: BTreeSet<_> = current
        .files
        .iter()
        .filter(|file| file.root == InstallRoot::Game)
        .map(|file| file.destination.to_uppercase())
        .collect();
    Ok(incoming
        .nsfw_mods
        .iter()
        .filter(|(name, paths)| {
            if current.mod_files.is_empty() {
                // Older packs do not say which mod a file belongs to.
                !paths.is_empty()
                    && paths
                        .iter()
                        .all(|path| installed.contains(&path.to_uppercase()))
            } else {
                current.mod_files.contains_key(*name)
            }
        })
        .map(|(name, _)| name.clone())
        .collect())
}

/// Works out what installing `incoming` would change, and that its folders can be written.
///
/// # Errors
///
/// Fails when the pack is invalid, another pack is installed, a file cannot be read, or a folder is
/// not writable or too full.
fn inspect(
    roots: [&PathBuf; 2],
    store: &Path,
    current: Option<&PackManifest>,
    incoming: &PackManifest,
) -> Result<InstallPreview> {
    validate(incoming)?;
    ensure!(
        current.is_none_or(|old| old.pack_id == incoming.pack_id),
        "A different pack is installed in this game folder. Undo it before installing this pack."
    );
    let mut preview = InstallPreview {
        installed: current.map(|pack| pack.version.clone()),
        incoming: incoming.version.clone(),
        up_to_date: current == Some(incoming),
        removals: Vec::new(),
        conflicts: Vec::new(),
        backup_bytes: 0,
        fingerprint: String::new(),
        required_space: [0; 2],
    };
    let mut folders = BTreeSet::new();
    let mut local = Vec::new();
    for (old, new) in changes(current, Some(incoming)).into_values() {
        let file = old.or(new).expect("a change has a file");
        let path = target(roots, file, false)?;
        let actual = if existing_regular_file(&path)? {
            Some(hash_reader(File::open(&path)?)?)
        } else {
            None
        };
        let name = format!(
            "{} / {}",
            match file.root {
                InstallRoot::Game => "Game",
                InstallRoot::Documents => "Documents",
            },
            file.destination
        );
        if new.is_some() && actual.is_none() {
            preview.up_to_date = false;
        }
        let edited_config = old.is_some() && is_pack_config(&file.destination);
        if let Some((hash, size)) = &actual {
            if old.is_none_or(|old| &old.sha256 != hash || old.size_bytes != *size) {
                if edited_config {
                    if new.is_some_and(|new| {
                        Some(new) != old && (&new.sha256 != hash || new.size_bytes != *size)
                    }) {
                        preview.backup_bytes = preview
                            .backup_bytes
                            .checked_add(*size)
                            .context("pack backup size overflow")?;
                    }
                    local.push(actual);
                    continue;
                }
                preview.conflicts.push(name.clone());
            } else if new.is_none() {
                preview.removals.push(name.clone());
            }
        }
        local.push(actual);
        if current != Some(incoming) || !preview.up_to_date {
            let mut parent = path.parent().context("install file has no parent")?;
            while !parent.is_dir() {
                parent = parent
                    .parent()
                    .context("install directory does not exist")?;
            }
            folders.insert(parent.to_path_buf());
            #[cfg(windows)]
            if path.is_file() && fs::metadata(&path)?.permissions().readonly() {
                preview.conflicts.push(format!(
                    "{name} is read-only. Clear the read-only setting before proceeding."
                ));
            }
        }
    }
    if !preview.up_to_date && preview.conflicts.is_empty() {
        for folder in folders {
            NamedTempFile::new_in(&folder).with_context(|| {
                format!(
                    "Cannot write in {}. Choose a writable folder or fix its permissions.",
                    folder.display()
                )
            })?;
        }
        preview.required_space = check_install_space(roots, store, incoming)?;
    }
    preview.fingerprint =
        hash_reader(serde_json::to_vec(&(roots, current, incoming, local))?.as_slice())?.0;
    Ok(preview)
}

/// Returns the space an install needs in the game and Documents folders.
///
/// Payloads missing from the store are counted, plus the largest file in each folder, because a
/// file is replaced only after its new copy is complete.
///
/// # Errors
///
/// Fails when a drive is too full or the total overflows.
fn check_install_space(
    roots: [&PathBuf; 2],
    store: &Path,
    manifest: &PackManifest,
) -> Result<[u64; 2]> {
    let mut seen = BTreeSet::new();
    let missing = bytes_required(manifest.files.iter().filter_map(|file| {
        if !seen.insert(&file.sha256) {
            return None;
        }
        match matches(&store.join(&file.sha256), file) {
            Ok(true) => None,
            Ok(false) => Some(Ok(file.size_bytes)),
            Err(error) => Some(Err(error)),
        }
    }))?;
    let largest = |root| {
        manifest
            .files
            .iter()
            .filter(|file| file.root == root)
            .map(|file| file.size_bytes)
            .max()
            .unwrap_or(0)
    };
    let game = missing
        .checked_add(largest(InstallRoot::Game))
        .context("pack size overflow")?;
    let documents = largest(InstallRoot::Documents);
    check_volumes([
        (roots[0].as_path(), game, "game drive"),
        (roots[1].as_path(), documents, "Documents drive"),
    ])?;
    Ok([game, documents])
}

/// Checks space per drive, adding up the folders that share one.
///
/// # Errors
///
/// Fails when a drive is too full.
fn check_volumes<'a>(locations: impl IntoIterator<Item = (&'a Path, u64, &'a str)>) -> Result<()> {
    let mut volumes = BTreeMap::new();
    for (path, required, label) in locations {
        if required == 0 {
            continue;
        }
        if let Some(volume) = volume_key(path) {
            let (_, total, labels) = volumes.entry(volume).or_insert((path, 0_u64, Vec::new()));
            *total = total.checked_add(required).context("pack size overflow")?;
            labels.push(label);
        } else {
            check_space(path, required, label)?;
        }
    }
    for (path, total, labels) in volumes.into_values() {
        check_space(path, total, &labels.join(" / "))?;
    }
    Ok(())
}

/// Returns an ID for the drive that holds a path, or `None` when it cannot be determined.
#[cfg(unix)]
fn volume_key(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    Some(fs::metadata(path).ok()?.dev().to_string())
}

/// Returns an ID for the drive that holds a path, or `None` when it cannot be determined.
#[cfg(windows)]
fn volume_key(path: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
    };
    let path: Vec<_> = path
        .canonicalize()
        .ok()?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let mut mount = vec![0; path.len().max(260)];
    // Both pointers refer to live, null-terminated or zero-filled UTF-16 buffers.
    if unsafe { GetVolumePathNameW(path.as_ptr(), mount.as_mut_ptr(), mount.len() as u32) } == 0 {
        return None;
    }
    let mut name = [0; 64];
    let volume = if unsafe {
        GetVolumeNameForVolumeMountPointW(mount.as_ptr(), name.as_mut_ptr(), name.len() as u32)
    } != 0
    {
        &name[..]
    } else {
        // Network shares can supply a mount path without a local volume GUID.
        &mount[..]
    };
    let end = volume.iter().position(|unit| *unit == 0)?;
    Some(String::from_utf16_lossy(&volume[..end]).to_lowercase())
}

/// Adds up sizes.
///
/// # Errors
///
/// Fails on overflow, or with the first error among the sizes.
pub(crate) fn bytes_required(sizes: impl IntoIterator<Item = Result<u64>>) -> Result<u64> {
    sizes.into_iter().try_fold(0u64, |total, size| {
        total.checked_add(size?).context("pack size overflow")
    })
}

/// Checks for free space. `location` names the drive for the error.
///
/// # Errors
///
/// Fails when the space is too small or cannot be determined.
pub(crate) fn check_space(path: &Path, required: u64, location: &str) -> Result<()> {
    if required != 0 {
        let available = fs2::available_space(path)
            .with_context(|| format!("checking free space on the {location}"))?;
        ensure!(
            available >= required,
            "Free up {} bytes on the {location}, then try again.",
            required.saturating_sub(available)
        );
    }
    Ok(())
}

/// Checks that Fallout 76 is not running.
///
/// # Errors
///
/// Fails when it is, or when the processes cannot be listed.
pub(crate) fn check_game_closed() -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// Win32 flag that keeps a console window from flashing up.
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let output = std::process::Command::new("tasklist.exe")
            .args(["/FO", "CSV", "/NH"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .context("checking whether Fallout 76 is running")?;
        ensure!(
            output.status.success(),
            "Windows could not check whether Fallout 76 is running"
        );
        let running = String::from_utf8_lossy(&output.stdout).lines().any(|line| {
            line.split(',').next().is_some_and(|name| {
                let name = name.trim_matches('"');
                name.eq_ignore_ascii_case("Fallout76.exe")
                    || name.eq_ignore_ascii_case("Project76_GamePass.exe")
            })
        });
        ensure!(!running, "Close Fallout 76, then try again.");
    }
    #[cfg(target_os = "linux")]
    {
        let running = fs::read_dir("/proc")
            .context("checking whether Fallout 76 is running")?
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .as_encoded_bytes()
                    .iter()
                    .all(u8::is_ascii_digit)
            })
            .filter_map(|entry| fs::read_to_string(entry.path().join("comm")).ok())
            .any(|name| name.trim().eq_ignore_ascii_case("Fallout76.exe"));
        ensure!(!running, "Close Fallout 76, then try again.");
    }
    Ok(())
}

/// Adds a pack's archives to the known ones.
fn remember_archives(known: &mut ArchiveLists, selection: &ArchiveLists) {
    for name in selection.archive2.iter().chain(&selection.index) {
        if !known
            .index
            .iter()
            .any(|prior| prior.eq_ignore_ascii_case(name))
        {
            known.index.push(name.clone());
        }
    }
}

/// Checks the rules for installing on top of those for a manifest.
///
/// # Errors
///
/// Fails when a file would replace the installer's data or the game's INI, or is also a folder in
/// the pack.
fn validate(manifest: &PackManifest) -> Result<()> {
    manifest.validate()?;
    let mut paths = BTreeSet::new();
    for file in &manifest.files {
        let name = file.destination.to_uppercase();
        ensure!(
            name.split('/').next() != Some(".BRAHMIN-PACK"),
            "reserved installer destination"
        );
        ensure!(
            !matches!(name.as_str(), "FALLOUT76CUSTOM.INI" | "PROJECT76CUSTOM.INI"),
            "the game INI must be handled by the config workflow"
        );
        paths.insert((file.root, name));
    }
    for (root, name) in &paths {
        for (index, _) in name.match_indices('/') {
            ensure!(
                !paths.contains(&(*root, name[..index].to_owned())),
                "file conflicts with a pack directory: {name}"
            );
        }
    }
    Ok(())
}

/// A file before and after a change. Either may be missing.
type Change<'a> = (Option<&'a PackFile>, Option<&'a PackFile>);

/// Pairs the files of two packs by install path.
fn changes<'a>(
    old: Option<&'a PackManifest>,
    new: Option<&'a PackManifest>,
) -> BTreeMap<DestinationKey, Change<'a>> {
    let mut changes = BTreeMap::<_, Change<'_>>::new();
    for file in old.into_iter().flat_map(|manifest| &manifest.files) {
        changes
            .entry((file.root, file.destination.to_uppercase()))
            .or_default()
            .0 = Some(file);
    }
    for file in new.into_iter().flat_map(|manifest| &manifest.files) {
        changes
            .entry((file.root, file.destination.to_uppercase()))
            .or_default()
            .1 = Some(file);
    }
    changes
}

/// Checks every local file before a change, and backs up edited configs when their replacement was
/// approved.
///
/// Returns the configs to leave alone, and a copy of `previous` with the backed-up contents.
///
/// # Errors
///
/// Fails when a file is in the way, a payload is missing, or space is short. Returns
/// [`ConfigReview`] when edited configs need a decision.
fn preflight(
    roots: [&PathBuf; 2],
    store: &Path,
    previous: Option<&PackManifest>,
    next: Option<&PackManifest>,
    configs: ConfigPolicy,
) -> Result<(BTreeSet<DestinationKey>, Option<PackManifest>)> {
    let mut kept = BTreeSet::new();
    let mut edited = Vec::new();
    for (key, (old, new)) in changes(previous, next) {
        #[cfg(not(windows))]
        if let (Some(old), Some(new)) = (old, new) {
            ensure!(
                old.destination == new.destination,
                "case-only renames require Windows"
            );
        }
        let file = old.or(new).expect("a change has a file");
        let path = target(roots, file, false)?;
        if existing_regular_file(&path)? {
            let (sha256, size_bytes) = hash_reader(File::open(&path)?)?;
            if old.is_none_or(|old| old.sha256 != sha256 || old.size_bytes != size_bytes) {
                ensure!(
                    old.is_some() && is_pack_config(&file.destination),
                    "existing file conflicts with the pack: {}",
                    file.destination
                );
                if matches!(configs, ConfigPolicy::Keep)
                    || new.is_none()
                    || old == new
                    || new.is_some_and(|new| new.sha256 == sha256 && new.size_bytes == size_bytes)
                {
                    kept.insert(key);
                    continue;
                }
                edited.push(PackFile {
                    sha256,
                    size_bytes,
                    ..file.clone()
                });
            }
        }
        for file in old.into_iter().chain(new) {
            ensure!(
                matches(&store.join(&file.sha256), file)?,
                "missing verified recovery data for {}",
                file.destination
            );
        }
    }

    if edited.is_empty() && !matches!(configs, ConfigPolicy::Replace(_)) {
        return Ok((kept, None));
    }
    let review = ConfigReview {
        manifest_hash: hash_reader(serde_json::to_vec(&next)?.as_slice())?.0,
        files: edited,
    };
    match configs {
        ConfigPolicy::Review => Err(review.into()),
        ConfigPolicy::Replace(approved) if approved != review && !review.files.is_empty() => {
            Err(review.into())
        }
        ConfigPolicy::Replace(approved) => {
            ensure!(
                approved == review,
                "The config review changed. Start the update again."
            );
            let mut seen = BTreeSet::new();
            let bytes = bytes_required(review.files.iter().filter_map(|file| {
                if !seen.insert(&file.sha256) {
                    return None;
                }
                match matches(&store.join(&file.sha256), file) {
                    Ok(true) => None,
                    Ok(false) => Some(Ok(file.size_bytes)),
                    Err(error) => Some(Err(error)),
                }
            }))?;
            let replacement = next
                .into_iter()
                .flat_map(|pack| &pack.files)
                .filter(|file| file.root == InstallRoot::Game)
                .map(|file| file.size_bytes)
                .max()
                .unwrap_or(0);
            check_space(
                roots[0],
                bytes
                    .checked_add(replacement)
                    .context("pack size overflow")?,
                "game drive for config backups and replacements",
            )?;
            let mut snapshot = previous
                .cloned()
                .context("missing prior config ownership")?;
            for edited in review.files {
                let path = target(roots, &edited, false)?;
                let backup = store.join(&edited.sha256);
                if !matches(&backup, &edited)? {
                    copy_verified(&path, &backup, &edited)
                        .with_context(|| format!("backing up {}", edited.destination))?;
                }
                let file = snapshot
                    .files
                    .iter_mut()
                    .find(|file| file.root == edited.root && file.destination == edited.destination)
                    .context("missing prior config")?;
                *file = edited;
            }
            Ok((kept, Some(snapshot)))
        }
        ConfigPolicy::Keep => unreachable!("kept configs do not need review"),
    }
}

/// Returns whether a file is a config by its extension. An edited config is kept, while any other
/// edited file is a conflict.
fn is_pack_config(destination: &str) -> bool {
    Path::new(destination)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "ini" | "json" | "toml" | "yaml" | "yml" | "cfg"
            )
        })
}

/// Changes the files of `from` into those of `to`. Files that already match are skipped, so it can
/// also continue or reverse an interrupted change.
///
/// # Errors
///
/// Fails when a file matches neither pack, or cannot be written or deleted.
fn reconcile(
    roots: [&PathBuf; 2],
    store: &Path,
    from: Option<&PackManifest>,
    to: Option<&PackManifest>,
    kept: &BTreeSet<DestinationKey>,
) -> Result<()> {
    for (key, (old, new)) in changes(from, to) {
        if kept.contains(&key) {
            continue;
        }
        let file = new.or(old).expect("a change has a file");
        let path = target(roots, file, false)?;
        if let Some(new) = new
            && matches(&path, new)?
        {
            continue;
        }
        let exists = existing_regular_file(&path)?;
        if exists {
            ensure!(
                old.map(|old| matches(&path, old))
                    .transpose()?
                    .unwrap_or(false),
                "file changed during install: {}",
                file.destination
            );
        }
        if let Some(new) = new {
            let path = target(roots, new, true)?;
            copy_verified(&store.join(&new.sha256), &path, new)?;
        } else if exists {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

/// Returns a pack file's local path. With `create`, missing folders are created.
///
/// # Errors
///
/// Fails when a folder on the way is a link or cannot be created.
fn target(roots: [&PathBuf; 2], file: &PackFile, create: bool) -> Result<PathBuf> {
    let root = match file.root {
        InstallRoot::Game => roots[0],
        InstallRoot::Documents => roots[1],
    };
    destination(root, &file.destination, create)
}

/// Returns whether a file exists with the expected contents.
///
/// # Errors
///
/// Fails when the path is unsafe or cannot be read.
pub(crate) fn matches(path: &Path, file: &PackFile) -> Result<bool> {
    Ok(existing_regular_file(path)?
        && hash_reader(File::open(path)?)? == (file.sha256.clone(), file.size_bytes))
}

/// Copies a file in one step and verifies the copy.
///
/// # Errors
///
/// Fails when the source is missing or has other contents, or the copy cannot be written.
fn copy_verified(source: &Path, destination: &Path, file: &PackFile) -> Result<()> {
    ensure!(
        existing_regular_file(source)?,
        "missing payload for {}",
        file.destination
    );
    let mut temporary =
        NamedTempFile::new_in(destination.parent().context("destination has no parent")?)?;
    let mut writer = HashingWriter::new(temporary.as_file_mut());
    let size = io::copy(&mut File::open(source)?, &mut writer)?;
    ensure!(
        size == file.size_bytes && writer.finish() == file.sha256,
        "invalid payload for {}",
        file.destination
    );
    temporary.as_file().sync_all()?;
    temporary.persist(destination)?;
    Ok(())
}

/// Saves `state.json`.
///
/// # Errors
///
/// Fails when the file cannot be written.
fn save(path: &Path, record: &Record) -> Result<()> {
    write_json(
        path,
        &serde_json::to_vec(record)?,
        "saving pack recovery record",
    )
}

#[cfg(test)]
mod tests {
    /// Ignoring a running game skips only that check.
    #[test]
    fn ignoring_running_game_skips_only_the_process_probe() {
        let check = || anyhow::bail!("game is running");
        assert!(RunningGameCheck::RequireClosed.enforce_with(check).is_err());
        assert!(RunningGameCheck::Ignore.enforce_with(check).is_ok());
    }

    use super::*;

    /// A preview lists removals and conflicts, and an outdated approval installs nothing.
    #[test]
    fn previews_removals_and_conflicts_and_rejects_an_outdated_review() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let game = temp.path().join("game");
        let documents = temp.path().join("documents");
        let cache = temp.path().join("cache");
        for folder in [&game, &documents, &cache] {
            fs::create_dir(folder)?;
        }
        let payload = |name: &str, bytes: &[u8]| -> Result<PackFile> {
            let (sha256, size_bytes) = hash_reader(bytes)?;
            fs::write(cache.join(&sha256), bytes)?;
            Ok(PackFile {
                root: InstallRoot::Game,
                destination: name.into(),
                sha256,
                size_bytes,
            })
        };
        let original = PackManifest {
            schema_version: 1,
            pack_id: "fixture".into(),
            version: "1".into(),
            files: vec![payload("Data/old.ba2", b"old")?],
            archives: Default::default(),
            nsfw_mods: Default::default(),
            mod_files: Default::default(),
            legacy_xscal: (),
        };
        let loadorder = b"# original xScal comments\r\nPlugin-B.dll\r\nPlugin-A.dll\r\n";
        let incoming = PackManifest {
            version: "2".into(),
            files: vec![
                payload("dxgi.dll", b"bundled dll")?,
                payload("Data/XSCAL/Plugins/loadorder.txt", loadorder)?,
            ],
            ..original.clone()
        };
        let apply = |manifest, reviewed| {
            run(
                &game,
                &documents,
                Action::Apply {
                    manifest,
                    cache: &cache,
                    configs: ConfigPolicy::Keep,
                    reviewed,
                },
            )
        };
        let review = |manifest| -> Result<InstallPreview> {
            let (output, result) = std::sync::mpsc::channel();
            run(&game, &documents, Action::Preview { manifest, output })?;
            Ok(result.recv()?)
        };
        apply(&original, None)?;
        assert!(review(&original)?.up_to_date);
        fs::write(game.join("dxgi.dll"), b"local dll")?;
        let blocked = review(&incoming)?;
        assert_eq!(blocked.conflicts, ["Game / dxgi.dll"]);
        assert_eq!(blocked.removals, ["Game / Data/old.ba2"]);
        fs::remove_file(game.join("dxgi.dll"))?;
        assert!(apply(&incoming, Some(&blocked)).is_err());
        assert!(game.join("Data/old.ba2").exists());
        let approved = review(&incoming)?;
        assert!(approved.conflicts.is_empty());
        apply(&incoming, Some(&approved))?;
        assert!(!game.join("Data/old.ba2").exists());
        assert_eq!(
            fs::read(game.join("Data/XSCAL/Plugins/loadorder.txt"))?,
            loadorder
        );
        Ok(())
    }

    /// Edited configs stay unless their exact contents were approved for replacement. Undo and
    /// crash recovery bring them back.
    #[test]
    fn keeps_configs_or_replaces_only_reviewed_bytes_and_restores_the_backup() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let game = temp.path().join("game");
        let documents = temp.path().join("documents");
        let cache = temp.path().join("cache");
        for directory in [&game, &documents, &cache] {
            fs::create_dir(directory)?;
        }
        let name = "plugin.ini";
        let config = documents.join(name);
        let manifest = |version: &str, bytes: &[u8]| -> Result<PackManifest> {
            let (sha256, size_bytes) = hash_reader(bytes)?;
            fs::write(cache.join(&sha256), bytes)?;
            Ok(PackManifest {
                schema_version: 1,
                pack_id: "fixture".into(),
                version: version.into(),
                files: vec![PackFile {
                    root: InstallRoot::Documents,
                    destination: name.into(),
                    sha256,
                    size_bytes,
                }],
                archives: Default::default(),
                nsfw_mods: Default::default(),
                mod_files: Default::default(),
                legacy_xscal: (),
            })
        };
        let apply = |manifest, configs| {
            run(
                &game,
                &documents,
                Action::Apply {
                    manifest,
                    cache: &cache,
                    configs,
                    reviewed: None,
                },
            )
        };
        let first = manifest("1", b"first published config")?;
        let second = manifest("2", b"second published config")?;
        let third = manifest("3", b"third published config")?;
        apply(&first, ConfigPolicy::Keep)?;
        fs::write(&config, b"edited config")?;
        apply(&second, ConfigPolicy::Keep)?;
        assert_eq!(fs::read(&config)?, b"edited config");

        let review = apply(&third, ConfigPolicy::Review)
            .unwrap_err()
            .downcast::<ConfigReview>()?;
        assert_eq!(review.files.len(), 1);
        assert_eq!(fs::read(&config)?, b"edited config");
        fs::write(&config, b"edited after review")?;
        let fresh = apply(&third, ConfigPolicy::Replace(review))
            .unwrap_err()
            .downcast::<ConfigReview>()?;
        assert_eq!(fs::read(&config)?, b"edited after review");

        let edited_hash = fresh.files[0].sha256.clone();
        apply(&third, ConfigPolicy::Replace(fresh))?;
        assert_eq!(fs::read(&config)?, b"third published config");
        let record_path = game.join(STATE_DIR).join("state.json");
        let mut record: Record = serde_json::from_reader(File::open(&record_path)?)?;
        assert_eq!(record.config_backups, BTreeSet::from([edited_hash]));
        let backup = record.undo.clone();
        run(&game, &documents, Action::Undo)?;
        assert_eq!(fs::read(&config)?, b"edited after review");

        // Simulate an interruption after replacing the config, before committing the update.
        record.current = Some(second.clone());
        record.pending = Some(Transaction {
            next: Some(third.clone()),
            backed_up_previous: backup,
            ..Transaction::default()
        });
        save(&record_path, &record)?;
        fs::write(&config, b"third published config")?;
        apply(&second, ConfigPolicy::Keep)?;
        assert_eq!(fs::read(&config)?, b"edited after review");
        Ok(())
    }

    /// Payloads of packs that undo can no longer reach are deleted. Small files and recorded config
    /// backups stay.
    #[test]
    fn deletes_payloads_that_undo_no_longer_needs() -> Result<()> {
        let game = tempfile::tempdir()?;
        let documents = tempfile::tempdir()?;
        let cache = tempfile::tempdir()?;
        let size = usize::try_from(SMALL_FILE_BYTES)? + 1;
        let manifest = |version: &str, byte: u8| -> Result<PackManifest> {
            let bytes = vec![byte; size];
            let (sha256, size_bytes) = hash_reader(bytes.as_slice())?;
            fs::write(cache.path().join(&sha256), bytes)?;
            Ok(PackManifest {
                schema_version: 1,
                pack_id: "fixture".into(),
                version: version.into(),
                archives: Default::default(),
                nsfw_mods: Default::default(),
                mod_files: Default::default(),
                legacy_xscal: (),
                files: vec![PackFile {
                    root: InstallRoot::Game,
                    destination: "Data/fixture.ba2".into(),
                    sha256,
                    size_bytes,
                }],
            })
        };
        let install = |manifest: &PackManifest| {
            run(
                game.path(),
                documents.path(),
                Action::Apply {
                    manifest,
                    cache: cache.path(),
                    configs: ConfigPolicy::Keep,
                    reviewed: None,
                },
            )
        };
        let packs = [manifest("1", 1)?, manifest("2", 2)?, manifest("3", 3)?];
        let store = payload_store(game.path());
        let stored = |pack: &PackManifest| store.join(&pack.files[0].sha256).exists();
        install(&packs[0])?;
        install(&packs[1])?;
        assert!(stored(&packs[0]) && stored(&packs[1]));

        let small = store.join("a".repeat(64));
        fs::write(&small, b"possible config backup")?;
        let backup = "b".repeat(64);
        fs::write(store.join(&backup), vec![0; size])?;
        fs::write(store.join(".tmpAbC123"), b"cut off")?;
        let path = game.path().join(STATE_DIR).join("state.json");
        let mut record: Record = serde_json::from_reader(File::open(&path)?)?;
        record.config_backups.insert(backup.clone());
        save(&path, &record)?;

        install(&packs[2])?;
        assert!(!stored(&packs[0]) && stored(&packs[1]) && stored(&packs[2]));
        assert!(small.exists() && store.join(&backup).exists());
        assert!(!store.join(".tmpAbC123").exists());
        run(game.path(), documents.path(), Action::Undo)?;
        assert_eq!(
            fs::read(game.path().join("Data/fixture.ba2"))?,
            vec![2; size]
        );
        Ok(())
    }

    /// Install, update, undo, and recovery work, and an edited game file stops an update.
    #[test]
    fn installs_updates_recovers_and_undoes_in_fixture_directories() -> Result<()> {
        let game = tempfile::tempdir()?;
        let documents = tempfile::tempdir()?;
        let cache = tempfile::tempdir()?;
        let manifest = |version: &str, bytes: &[u8]| -> Result<PackManifest> {
            let (sha256, size_bytes) = hash_reader(bytes)?;
            fs::write(cache.path().join(&sha256), bytes)?;
            Ok(PackManifest {
                schema_version: 1,
                pack_id: "fixture".into(),
                version: version.into(),
                archives: Default::default(),
                nsfw_mods: Default::default(),
                mod_files: Default::default(),
                legacy_xscal: (),
                files: vec![PackFile {
                    root: InstallRoot::Game,
                    destination: "Data/fixture.ba2".into(),
                    sha256,
                    size_bytes,
                }],
            })
        };
        let first = manifest("1", b"first")?;
        let second = manifest("2", b"second")?;
        let install = |manifest| {
            run(
                game.path(),
                documents.path(),
                Action::Apply {
                    manifest,
                    cache: cache.path(),
                    configs: ConfigPolicy::Keep,
                    reviewed: None,
                },
            )
        };
        let target = game.path().join("Data/fixture.ba2");
        install(&first)?;
        assert_eq!(fs::read(&target)?, b"first");
        install(&second)?;
        assert_eq!(fs::read(&target)?, b"second");
        run(game.path(), documents.path(), Action::Undo)?;
        assert_eq!(fs::read(&target)?, b"first");

        let path = game.path().join(STATE_DIR).join("state.json");
        let mut record: Record = serde_json::from_reader(File::open(&path)?)?;
        record.pending = Some(Transaction {
            next: Some(second.clone()),
            ..Transaction::default()
        });
        save(&path, &record)?;
        fs::write(&target, b"second")?;
        install(&first)?;
        assert_eq!(fs::read(&target)?, b"first");

        fs::write(&target, b"player edit")?;
        assert!(install(&second).is_err());
        assert_eq!(fs::read(&target)?, b"player edit");
        Ok(())
    }
}
