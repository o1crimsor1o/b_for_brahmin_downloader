//! Locations of B for Brahmin data on this computer.
//!
//! The B for Brahmin mod manager keeps its settings in `state.json` in its platform data directory.
//! That directory is named `F76Manager`, not after the app, so do not rename it here.

use std::{
    fs::File,
    io::{BufReader, ErrorKind},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use directories::{ProjectDirs, UserDirs};
use serde::Deserialize;

/// The part of the manager's `state.json` that names its mod library.
#[derive(Deserialize)]
struct BrahminState {
    /// Configured library folder. The default is used when it is missing.
    library_dir: Option<PathBuf>,
}

/// Where the manager says Fallout 76 is installed.
#[derive(Default, Deserialize)]
pub struct ManagerGameLocation {
    /// Game folder.
    pub game_dir: Option<PathBuf>,
    /// Wine or Proton prefix the game runs in.
    pub prefix: Option<PathBuf>,
}

/// Returns the manager's saved game location, or empty fields when it cannot be read.
///
/// This only prefills paths the user can change, so a missing or invalid `state.json` is not an
/// error.
pub fn manager_game_location() -> ManagerGameLocation {
    ProjectDirs::from("org", "F76Manager", "F76Manager")
        .and_then(|dirs| File::open(dirs.data_dir().join("state.json")).ok())
        .and_then(|file| serde_json::from_reader(BufReader::new(file)).ok())
        .unwrap_or_default()
}

/// Finds the configured library for an initialized B-for-Brahmin installation.
///
/// Returns `None` when the manager has never saved its state.
///
/// # Errors
///
/// Fails when `state.json` exists but cannot be read or parsed.
pub fn detect_mod_directory() -> Result<Option<PathBuf>> {
    let Some(dirs) = ProjectDirs::from("org", "F76Manager", "F76Manager") else {
        return Ok(None);
    };
    read_mod_directory(dirs.data_dir())
}

/// Where the downloader saves B-for-Brahmin apps: `BRAHMIN_APPS_DIR` when set, otherwise
/// `B-for-Brahmin apps` in the Downloads folder (or the home folder without one).
///
/// Returns `None` when there is no override and the user's home folder is unknown.
pub fn default_apps_directory() -> Option<PathBuf> {
    if let Some(directory) = std::env::var_os("BRAHMIN_APPS_DIR").filter(|value| !value.is_empty())
    {
        return Some(PathBuf::from(directory));
    }
    let dirs = UserDirs::new()?;
    let parent = dirs.download_dir().unwrap_or(dirs.home_dir());
    Some(parent.join("B-for-Brahmin apps"))
}

/// Where the downloader keeps the last catalog it loaded from each link.
///
/// Returns `None` when the platform cache folder is unknown.
pub fn downloader_cache_directory() -> Option<PathBuf> {
    ProjectDirs::from("org", "B-for-Brahmin", "brahmin-client").map(|dirs| dirs.cache_dir().into())
}

/// Where the pack installer keeps its working data. Returns `None` when the platform data folder is
/// unknown.
pub fn pack_data_directory() -> Option<PathBuf> {
    ProjectDirs::from("org", "B-for-Brahmin", "brahmin-client")
        .map(|dirs| dirs.data_local_dir().join("pack"))
}

/// Reads the mod library folder from a manager data directory. The default is `f76manager-mods`
/// beside `state.json`, and `None` means there is no state file.
///
/// # Errors
///
/// Fails when `state.json` exists but cannot be read or parsed.
pub fn read_mod_directory(data_dir: &Path) -> Result<Option<PathBuf>> {
    let path = data_dir.join("state.json");
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("opening {path:?}")),
    };
    let state: BrahminState = serde_json::from_reader(BufReader::new(file))
        .with_context(|| format!("reading {path:?}"))?;
    Ok(Some(
        state
            .library_dir
            .unwrap_or_else(|| data_dir.join("f76manager-mods")),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A missing state file, a default library, and a configured library are told apart.
    #[test]
    fn uses_the_configured_library_or_the_existing_app_default() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state_path = dir.path().join("state.json");
        assert_eq!(read_mod_directory(dir.path())?, None);

        std::fs::write(&state_path, "{}")?;
        assert_eq!(
            read_mod_directory(dir.path())?,
            Some(dir.path().join("f76manager-mods"))
        );

        let custom = dir.path().join("custom");
        std::fs::write(
            &state_path,
            serde_json::to_vec(&serde_json::json!({"library_dir": custom}))?,
        )?;
        assert_eq!(read_mod_directory(dir.path())?, Some(custom));
        Ok(())
    }
}
