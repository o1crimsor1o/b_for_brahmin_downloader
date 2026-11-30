use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::manifest::ManifestFile;

pub const INSTALLED_MODS_FILENAME: &str = "installed_mods.json";
pub const DOWNLOAD_QUEUE_FILENAME: &str = "download_queue.json";

#[derive(Debug, Deserialize, Serialize)]
pub struct InstalledMods {
    pub schema_version: u32,
    pub mods: BTreeMap<String, InstalledMod>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct InstalledMod {
    pub version: String,
    pub filenames: Vec<String>,
}

impl InstalledMods {
    /// Call before removing a file from a mod being updated or uninstalled.
    pub fn referenced_by_other_mod(&self, mod_id: &str, filename: &str) -> bool {
        let key = filename.to_lowercase();
        self.mods.iter().any(|(id, entry)| {
            id != mod_id
                && entry
                    .filenames
                    .iter()
                    .any(|name| name.to_lowercase() == key)
        })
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
