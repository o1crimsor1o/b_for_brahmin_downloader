//! Records the downloader keeps about installed, queued, and interrupted work.
//!
//! Each record is one JSON file with its own schema version. These are formats only: the downloader
//! does the locking and atomic writes.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::manifest::{App, ManifestFile, Mod, Platform, UpdatePolicy};

/// File name of [`InstalledMods`] in the `.staging` directory.
pub const INSTALLED_MODS_FILENAME: &str = "installed_mods.json";
/// File name of [`DownloadQueue`] in the `.staging` directory.
pub const DOWNLOAD_QUEUE_FILENAME: &str = "download_queue.json";
/// File name of [`QueuedMods`] in the `.staging` directory.
pub const QUEUED_MODS_FILENAME: &str = "queued_mods.json";
/// File name of [`InstalledApps`], kept in the apps directory beside the downloaded builds.
pub const INSTALLED_APPS_FILENAME: &str = ".brahmin-apps.json";

/// What the downloader installed into one mods directory. Updates and uninstalls only remove files listed here.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct InstalledMods {
    /// Format version. See [`InstalledMods::SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Installed mods by ID.
    pub mods: BTreeMap<String, InstalledMod>,
}

/// One mod as it was installed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct InstalledMod {
    /// Published version that was installed.
    pub version: String,
    /// Every file of that version, including configs that were kept.
    pub files: Vec<InstalledFile>,
}

/// A file as the downloader placed it. A file on disk that no longer matches was changed by the user and is kept.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct InstalledFile {
    /// Slash-separated path relative to the mods directory.
    pub filename: String,
    /// Expected SHA-256. For a kept config, this is the hash it was first installed with.
    pub sha256: String,
    /// Size in bytes.
    pub size_bytes: u64,
    /// Policy the file was installed under.
    pub update_policy: UpdatePolicy,
}

/// How a local copy compares with the published version.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstallState {
    /// No record of it here.
    NotInstalled,
    /// Matches the published version.
    Installed,
    /// Recorded, but the published version differs.
    UpdateAvailable,
}

impl InstalledMods {
    /// Format version this build reads and writes.
    pub const SCHEMA_VERSION: u32 = 1;

    /// Returns whether another installed mod lists the same file, ignoring letter case.
    ///
    /// Call before removing a file from a mod being updated or uninstalled.
    pub fn referenced_by_other_mod(&self, mod_id: &str, filename: &str) -> bool {
        let key = filename.to_lowercase();
        self.mods.iter().any(|(id, entry)| {
            id != mod_id
                && entry
                    .files
                    .iter()
                    .any(|file| file.filename.to_lowercase() == key)
        })
    }

    /// Compares the record with the published mod. Local edits to `install_if_missing` files don't count, and
    /// neither does a changed hash for one: the user's copy is kept either way.
    ///
    /// Filenames match regardless of letter case, because Windows treats them as the same file.
    pub fn state(&self, entry: &Mod) -> InstallState {
        let Some(installed) = self.mods.get(&entry.id) else {
            return InstallState::NotInstalled;
        };
        let recorded: BTreeMap<String, &InstalledFile> = installed
            .files
            .iter()
            .map(|file| (file.filename.to_lowercase(), file))
            .collect();
        let current = installed.version == entry.version
            && recorded.len() == entry.files.len()
            && entry.files.iter().all(|file| {
                recorded
                    .get(&file.filename.to_lowercase())
                    .is_some_and(|installed| {
                        file.update_policy == UpdatePolicy::InstallIfMissing
                            || installed.sha256.eq_ignore_ascii_case(&file.sha256)
                    })
            });
        if current {
            InstallState::Installed
        } else {
            InstallState::UpdateAvailable
        }
    }
}

/// Mods the user queued for download, in order. Each one leaves the list once it is installed.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct QueuedMods {
    /// Format version. See [`QueuedMods::SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Mod IDs, next one first.
    pub mods: Vec<String>,
}

impl QueuedMods {
    /// Format version this build reads and writes.
    pub const SCHEMA_VERSION: u32 = 1;
}

/// App builds this downloader saved into one apps directory.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct InstalledApps {
    /// Format version. See [`InstalledApps::SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Saved builds by app ID.
    pub apps: BTreeMap<String, InstalledApp>,
}

/// One saved app build.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct InstalledApp {
    /// Published version that was saved.
    pub version: String,
    /// File name in the apps directory.
    pub filename: String,
    /// SHA-256 of the saved build.
    pub sha256: String,
    /// Size in bytes.
    pub size_bytes: u64,
}

impl InstalledApps {
    /// Format version this build reads and writes.
    pub const SCHEMA_VERSION: u32 = 1;

    /// Compares the saved build with the published build for `platform`.
    ///
    /// Reports [`InstallState::NotInstalled`] when the app has no build for that platform.
    pub fn state(&self, app: &App, platform: Platform) -> InstallState {
        let (Some(installed), Some(build)) = (self.apps.get(&app.id), app.build(platform)) else {
            return InstallState::NotInstalled;
        };
        if installed.version == app.version
            && installed.filename == build.filename
            && installed.sha256.eq_ignore_ascii_case(&build.sha256)
        {
            InstallState::Installed
        } else {
            InstallState::UpdateAvailable
        }
    }
}

/// An install that is moving verified files into place.
///
/// It is written before the first file moves and removed after the last, so finding one means an
/// install was interrupted.
#[derive(Debug, Deserialize, Serialize)]
pub struct DownloadQueue {
    /// Format version.
    pub schema_version: u32,
    /// Mods being installed.
    pub mods: Vec<QueuedMod>,
}

/// A mod being installed.
#[derive(Debug, Deserialize, Serialize)]
pub struct QueuedMod {
    /// Mod ID.
    pub id: String,
    /// Version being installed.
    pub version: String,
    /// Files to place and how far each one got.
    pub files: Vec<QueuedFile>,
    /// The mod's other files. They need no work: an up-to-date file is [`DownloadStatus::Verified`]
    /// and a kept config is [`DownloadStatus::Preserved`].
    ///
    /// `None` in records from before 0.37.5, which therefore do not say what the whole mod is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_place: Option<Vec<QueuedFile>>,
}

/// One file of an interrupted install.
#[derive(Debug, Deserialize, Serialize)]
pub struct QueuedFile {
    /// The published file. Its fields sit beside `status` in the JSON.
    #[serde(flatten)]
    pub file: ManifestFile,
    /// How far the file got.
    #[serde(default)]
    pub status: DownloadStatus,
}

/// Progress of a file in a [`DownloadQueue`].
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadStatus {
    /// Not downloaded or checked yet.
    #[default]
    Pending,
    /// A verified copy is staged and ready to move.
    Verified,
    /// The user's existing config is kept instead.
    Preserved,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a one-byte manifest file.
    fn file(filename: &str, sha256: &str, update_policy: UpdatePolicy) -> ManifestFile {
        ManifestFile {
            filename: filename.into(),
            path: format!("mods/{filename}"),
            sha256: sha256.into(),
            size_bytes: 1,
            update_policy,
        }
    }

    /// Builds the record left by installing `entry` unchanged.
    fn installed(entry: &Mod) -> InstalledMod {
        InstalledMod {
            version: entry.version.clone(),
            files: entry
                .files
                .iter()
                .map(|file| InstalledFile {
                    filename: file.filename.clone(),
                    sha256: file.sha256.clone(),
                    size_bytes: file.size_bytes,
                    update_policy: file.update_policy,
                })
                .collect(),
        }
    }

    /// Hash, file-list, and version changes are updates. A changed config hash or letter case is
    /// not.
    #[test]
    fn reports_updates_but_ignores_config_hashes_and_name_case() {
        let mut entry = Mod {
            id: "sample".into(),
            name: "Sample".into(),
            version: "1".into(),
            nexus_url: None,
            nsfw: false,
            presets: Vec::new(),
            requires: Vec::new(),
            files: vec![
                file("Sample.ba2", "aa", UpdatePolicy::Overwrite),
                file("sample.ini", "bb", UpdatePolicy::InstallIfMissing),
            ],
        };
        let mut record = InstalledMods {
            schema_version: InstalledMods::SCHEMA_VERSION,
            mods: BTreeMap::new(),
        };
        assert_eq!(record.state(&entry), InstallState::NotInstalled);
        record.mods.insert("sample".into(), installed(&entry));
        assert_eq!(record.state(&entry), InstallState::Installed);

        entry.files[0].filename = "sample.BA2".into();
        entry.files[1].sha256 = "cc".into();
        assert_eq!(record.state(&entry), InstallState::Installed);

        entry.files[0].sha256 = "dd".into();
        assert_eq!(record.state(&entry), InstallState::UpdateAvailable);
        entry.files[0].sha256 = "aa".into();
        entry.files.pop();
        assert_eq!(record.state(&entry), InstallState::UpdateAvailable);
        entry
            .files
            .push(file("sample.ini", "bb", UpdatePolicy::InstallIfMissing));
        entry.version = "2".into();
        assert_eq!(record.state(&entry), InstallState::UpdateAvailable);

        assert!(!record.referenced_by_other_mod("sample", "SAMPLE.ba2"));
        assert!(record.referenced_by_other_mod("other", "SAMPLE.ba2"));
    }
}
