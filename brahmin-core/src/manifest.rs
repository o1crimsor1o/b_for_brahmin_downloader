//! The public mod catalog, `fallout76_mods_versions.json`.
//!
//! The publisher writes this file and the downloader trusts it only after [`Manifest::validate`].
//! It names files that will be created on Windows and Linux, so its paths must be safe on both. The
//! field names are a published format: see section 2A of `plan.md` before changing them.

use std::collections::{HashMap, HashSet};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::integrity::is_sha256;

/// Name of the catalog file at the root of the share.
pub const MANIFEST_FILENAME: &str = "fallout76_mods_versions.json";

/// The published catalog of mods, apps, and presets.
///
/// Deserializing does not validate it. Call [`Manifest::validate`] before using any entry.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Manifest {
    /// Format version. Only 1 is supported.
    pub schema_version: u32,
    /// RFC 3339 time of the publish, used to detect a new catalog.
    pub last_updated: String,
    /// Named mod selections, in display order.
    pub presets: Vec<Preset>,
    /// B for Brahmin family apps.
    pub apps: Vec<App>,
    /// Downloadable mods.
    pub mods: Vec<Mod>,
}

/// A named selection of mods.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Preset {
    /// Stable ID. Renaming a preset keeps it.
    pub id: String,
    /// Name shown to users.
    pub label: String,
    /// Explicit ordered membership. Older presets use per-mod tags or a built-in filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mod_ids: Option<Vec<String>>,
}

/// A B for Brahmin family app.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct App {
    /// Stable ID.
    pub id: String,
    /// Name shown to users.
    pub name: String,
    /// Version label. Any text is allowed.
    pub version: String,
    /// Project page.
    pub url: Option<String>,
    /// One build per platform.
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

/// A mod and every file it installs.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Mod {
    /// Stable ID.
    pub id: String,
    /// Name shown to users.
    pub name: String,
    /// Version label. Any text is allowed.
    pub version: String,
    /// Nexus Mods page.
    pub nexus_url: Option<String>,
    /// Whether the mod has adult content.
    pub nsfw: bool,
    /// IDs of presets this mod belongs to, for presets without explicit membership.
    #[serde(default)]
    pub presets: Vec<String>,
    /// IDs of mods this one needs. Shown to the user but not enforced.
    #[serde(default)]
    pub requires: Vec<String>,
    /// Files installed together. Never empty in a valid manifest.
    pub files: Vec<ManifestFile>,
}

/// One platform's build of an app.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AppFile {
    /// Platform the build runs on.
    pub platform: Platform,
    /// The downloadable file. Its fields sit beside `platform` in the JSON.
    #[serde(flatten)]
    pub file: ManifestFile,
}

/// An operating system that apps are built for.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    /// Linux.
    Linux,
    /// Windows.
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

    /// Returns the name shown to users.
    pub fn label(self) -> &'static str {
        match self {
            Self::Linux => "Linux",
            Self::Windows => "Windows",
        }
    }
}

/// A downloadable file.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ManifestFile {
    /// Slash-separated destination, relative to the mods directory for mods or the apps folder for
    /// apps.
    pub filename: String,
    /// Slash-separated path in the share. Treat it as opaque: the publisher may change its layout.
    pub path: String,
    /// SHA-256 of the contents, in hexadecimal.
    pub sha256: String,
    /// Exact size in bytes.
    pub size_bytes: u64,
    /// What an update does with an existing local copy.
    pub update_policy: UpdatePolicy,
}

/// What an update does with an existing local copy of a file.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdatePolicy {
    /// Replaces the local copy. Used for archives and app builds.
    Overwrite,
    /// Keeps the local copy, which may hold the user's edits. Used for configs.
    InstallIfMissing,
}

/// Validates a slash-separated path that can be used on Linux and Windows.
///
/// Rejects absolute paths, `.` and `..`, and everything Windows cannot store: reserved characters,
/// trailing spaces and dots, and device names.
///
/// # Examples
///
/// ```
/// use brahmin_core::manifest::is_relative_path;
///
/// assert!(is_relative_path("configs/mod.json"));
/// assert!(!is_relative_path("../mod.json"));
/// assert!(!is_relative_path("NUL.json"));
/// ```
pub fn is_relative_path(path: &str) -> bool {
    path.split('/').all(|component| {
        !matches!(component, "" | "." | "..")
            && !component.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
            && !component.ends_with([' ', '.'])
            && !component.chars().any(char::is_control)
            && !is_windows_device(component)
    })
}

/// Returns whether Windows would open a device instead of a file with this name.
///
/// Windows ignores the extension and trailing spaces, and accepts superscript digits for the `COM`
/// and `LPT` ports.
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

/// Checks that files with the given `(owner, filename)` pairs can all be installed side by side.
/// Owners only identify entries in errors.
///
/// # Errors
///
/// Fails when a filename is unsafe or inside `.staging`, two filenames differ only by letter case,
/// or one file is another's parent directory.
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
    // Every destination is recorded by now, so a file is caught whichever order it and its "child"
    // were listed in.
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
    /// Checks every rule the apps rely on when they use catalog entries.
    ///
    /// # Errors
    ///
    /// Fails when the schema version is unsupported, an ID is empty or repeated, a preset has no
    /// label or names an unknown mod, an entry has no files, a path or hash is malformed, or mod
    /// destinations collide.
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

/// Checks that IDs are present and unique. `kind` names them in errors.
///
/// # Errors
///
/// Fails on the first empty or repeated ID.
fn validate_ids<'a>(ids: impl IntoIterator<Item = &'a str>, kind: &str) -> Result<()> {
    let mut seen = HashSet::new();
    for id in ids {
        ensure!(!id.trim().is_empty(), "empty {kind} ID");
        ensure!(seen.insert(id), "duplicate {kind} ID {id:?}");
    }
    Ok(())
}

/// Checks an entry's file list.
///
/// # Errors
///
/// Fails when the list is empty or a filename, share path, or hash is malformed.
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

    /// Windows would write both files to the same path.
    #[test]
    fn rejects_case_insensitive_filename_collisions() {
        let error = validate_destinations([
            ("first", "Configs/Mod.json"),
            ("second", "configs/mod.JSON"),
        ])
        .unwrap_err();
        assert!(error.to_string().contains("filename collision"));
    }

    /// A file cannot also be the directory another file needs.
    #[test]
    fn rejects_file_and_directory_collision() {
        assert!(
            validate_destinations([("first", "Config"), ("second", "config/mod.json")]).is_err()
        );
    }

    /// Traversal, absolute paths, device names, and trailing dots are refused on every platform.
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
