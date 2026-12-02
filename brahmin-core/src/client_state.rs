use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::manifest::{App, ManifestFile, Mod, Platform, UpdatePolicy};

pub const INSTALLED_MODS_FILENAME: &str = "installed_mods.json";
pub const DOWNLOAD_QUEUE_FILENAME: &str = "download_queue.json";
pub const QUEUED_MODS_FILENAME: &str = "queued_mods.json";
/// Kept in the apps directory beside the downloaded builds.
pub const INSTALLED_APPS_FILENAME: &str = ".brahmin-apps.json";

/// What the downloader installed into one mods directory. Updates and uninstalls only remove files listed here.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct InstalledMods {
    pub schema_version: u32,
    pub mods: BTreeMap<String, InstalledMod>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct InstalledMod {
    pub version: String,
    pub files: Vec<InstalledFile>,
}

/// A file as the downloader placed it. A file on disk that no longer matches was changed by the user and is kept.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct InstalledFile {
    pub filename: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub update_policy: UpdatePolicy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstallState {
    NotInstalled,
    Installed,
    UpdateAvailable,
}

impl InstalledMods {
    pub const SCHEMA_VERSION: u32 = 1;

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
    pub schema_version: u32,
    pub mods: Vec<String>,
}

impl QueuedMods {
    pub const SCHEMA_VERSION: u32 = 1;
}

/// App builds this downloader saved into one apps directory.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct InstalledApps {
    pub schema_version: u32,
    pub apps: BTreeMap<String, InstalledApp>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct InstalledApp {
    pub version: String,
    pub filename: String,
    pub sha256: String,
    pub size_bytes: u64,
}

impl InstalledApps {
    pub const SCHEMA_VERSION: u32 = 1;

    /// Compares the saved build with the published build for `platform`.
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

#[derive(Debug, Deserialize, Serialize)]
pub struct DownloadQueue {
    pub schema_version: u32,
    pub mods: Vec<QueuedMod>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct QueuedMod {
    pub id: String,
    pub version: String,
    pub files: Vec<QueuedFile>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct QueuedFile {
    #[serde(flatten)]
    pub file: ManifestFile,
    #[serde(default)]
    pub status: DownloadStatus,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadStatus {
    #[default]
    Pending,
    Verified,
    Preserved,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(filename: &str, sha256: &str, update_policy: UpdatePolicy) -> ManifestFile {
        ManifestFile {
            filename: filename.into(),
            path: format!("mods/{filename}"),
            sha256: sha256.into(),
            size_bytes: 1,
            update_policy,
        }
    }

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
