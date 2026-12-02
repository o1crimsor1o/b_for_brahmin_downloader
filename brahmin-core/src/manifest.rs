use std::collections::{HashMap, HashSet};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::integrity::is_sha256;

pub const MANIFEST_FILENAME: &str = "fallout76_mods_versions.json";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Manifest {
    pub schema_version: u32,
    pub last_updated: String,
    pub presets: Vec<Preset>,
    pub apps: Vec<App>,
    pub mods: Vec<Mod>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Preset {
    pub id: String,
    pub label: String,
    /// Explicit ordered membership. Older presets use per-mod tags or a built-in filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mod_ids: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct App {
    pub id: String,
    pub name: String,
    pub version: String,
    pub url: Option<String>,
    pub files: Vec<AppFile>,
}

impl App {
    /// The build for `platform`, if the publisher shared one.
    pub fn build(&self, platform: Platform) -> Option<&ManifestFile> {
        self.files
            .iter()
            .find(|file| file.platform == platform)
            .map(|file| &file.file)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Mod {
    pub id: String,
    pub name: String,
    pub version: String,
    pub nexus_url: Option<String>,
    pub nsfw: bool,
    #[serde(default)]
    pub presets: Vec<String>,
    #[serde(default)]
    pub requires: Vec<String>,
    pub files: Vec<ManifestFile>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AppFile {
    pub platform: Platform,
    #[serde(flatten)]
    pub file: ManifestFile,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Linux,
    Windows,
}

impl Platform {
    /// The platform this program was built for.
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Linux
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Linux => "Linux",
            Self::Windows => "Windows",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ManifestFile {
    pub filename: String,
    pub path: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub update_policy: UpdatePolicy,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdatePolicy {
    Overwrite,
    InstallIfMissing,
}

/// Validates a slash-separated path that can be used on Linux and Windows.
pub fn is_relative_path(path: &str) -> bool {
    path.split('/').all(|component| {
        !matches!(component, "" | "." | "..")
            && !component.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
            && !component.ends_with([' ', '.'])
            && !component.chars().any(char::is_control)
            && !is_windows_device(component)
    })
}

fn is_windows_device(component: &str) -> bool {
    let stem = component.split('.').next().unwrap_or_default();
    let stem = stem.trim_end_matches(' ').to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

pub fn validate_destinations<'a>(
    files: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<()> {
    let mut seen = HashMap::new();
    for (owner, filename) in files {
        ensure!(
            is_relative_path(filename),
            "invalid filename {filename:?} in {owner:?}"
        );
        ensure!(
            !filename
                .split('/')
                .next()
                .is_some_and(|part| part.eq_ignore_ascii_case(".staging")),
            "filename {filename:?} in {owner:?} uses the staging directory"
        );
        if let Some((previous_owner, previous_filename)) =
            seen.insert(filename.to_lowercase(), (owner, filename))
        {
            anyhow::bail!(
                "filename collision: {previous_filename:?} in {previous_owner:?} and {filename:?} in {owner:?}"
            );
        }
    }
    for (key, &(owner, filename)) in &seen {
        for (index, _) in key.match_indices('/') {
            if let Some(&(previous_owner, previous_filename)) = seen.get(&key[..index]) {
                anyhow::bail!(
                    "filename collision: {previous_filename:?} in {previous_owner:?} is a parent of {filename:?} in {owner:?}"
                );
            }
        }
    }
    Ok(())
}

impl Manifest {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == 1,
            "unsupported manifest schema version {}",
            self.schema_version
        );
        validate_ids(self.mods.iter().map(|entry| entry.id.as_str()), "mod")?;
        validate_ids(self.apps.iter().map(|entry| entry.id.as_str()), "app")?;
        validate_ids(self.presets.iter().map(|entry| entry.id.as_str()), "preset")?;
        let mod_ids: HashSet<_> = self.mods.iter().map(|entry| entry.id.as_str()).collect();
        for preset in &self.presets {
            ensure!(
                !preset.label.trim().is_empty(),
                "empty label for preset {:?}",
                preset.id
            );
            if let Some(members) = &preset.mod_ids {
                validate_ids(members.iter().map(String::as_str), "preset member")?;
                for id in members {
                    ensure!(
                        mod_ids.contains(id.as_str()),
                        "unknown mod {id:?} in preset {:?}",
                        preset.id
                    );
                }
            }
        }
        for entry in &self.mods {
            validate_files(&entry.id, entry.files.iter())?;
        }
        for entry in &self.apps {
            validate_files(&entry.id, entry.files.iter().map(|file| &file.file))?;
        }
        validate_destinations(self.mods.iter().flat_map(|entry| {
            entry
                .files
                .iter()
                .map(|file| (entry.id.as_str(), file.filename.as_str()))
        }))
    }
}

fn validate_ids<'a>(ids: impl IntoIterator<Item = &'a str>, kind: &str) -> Result<()> {
    let mut seen = HashSet::new();
    for id in ids {
        ensure!(!id.trim().is_empty(), "empty {kind} ID");
        ensure!(seen.insert(id), "duplicate {kind} ID {id:?}");
    }
    Ok(())
}

fn validate_files<'a>(id: &str, files: impl IntoIterator<Item = &'a ManifestFile>) -> Result<()> {
    let mut files = files.into_iter().peekable();
    ensure!(files.peek().is_some(), "entry {id:?} has no files");
    for file in files {
        ensure!(
            is_relative_path(&file.filename),
            "invalid filename {:?} in {id:?}",
            file.filename
        );
        ensure!(
            is_relative_path(&file.path),
            "invalid share path {:?} in {id:?}",
            file.path
        );
        ensure!(
            is_sha256(&file.sha256),
            "invalid SHA-256 for {:?} in {id:?}",
            file.filename
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_case_insensitive_filename_collisions() {
        let error = validate_destinations([
            ("first", "Configs/Mod.json"),
            ("second", "configs/mod.JSON"),
        ])
        .unwrap_err();
        assert!(error.to_string().contains("filename collision"));
    }

    #[test]
    fn rejects_file_and_directory_collision() {
        assert!(
            validate_destinations([("first", "Config"), ("second", "config/mod.json")]).is_err()
        );
    }

    #[test]
    fn rejects_paths_unsafe_on_either_platform() {
        for path in [
            "../mod.ba2",
            "/mod.ba2",
            "D:/mod.ba2",
            "dir//mod.ba2",
            "NUL.json",
            "dir/CONIN$",
            "conout$.txt",
            "name.",
        ] {
            assert!(!is_relative_path(path), "{path}");
        }
        assert!(is_relative_path("configs/mod.json"));
    }
}
