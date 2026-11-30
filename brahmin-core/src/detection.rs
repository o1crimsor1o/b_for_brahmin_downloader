use std::{
    fs::File,
    io::{BufReader, ErrorKind},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::Deserialize;

#[derive(Deserialize)]
struct BrahminState {
    library_dir: Option<PathBuf>,
}

/// Finds the configured library for an initialized B-for-Brahmin installation.
pub fn detect_mod_directory() -> Result<Option<PathBuf>> {
    let Some(dirs) = ProjectDirs::from("org", "F76Manager", "F76Manager") else {
        return Ok(None);
    };
    read_mod_directory(dirs.data_dir())
}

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
