use std::{
    fs::{File, OpenOptions},
    io::{BufReader, BufWriter, ErrorKind, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use brahmin_core::catalog::AdminCatalog;
use serde::de::DeserializeOwned;
use tempfile::NamedTempFile;

pub fn private_staging() -> Result<tempfile::TempDir> {
    private_staging_in(&std::env::temp_dir())
}

/// Upload copies can be several gigabytes, and `/tmp` is often RAM-backed.
pub fn upload_staging() -> Result<tempfile::TempDir> {
    let dirs = directories::ProjectDirs::from("org", "B-for-Brahmin", "brahmin-admin")
        .context("locating the user cache directory for upload staging")?;
    let cache = dirs.cache_dir();
    std::fs::create_dir_all(cache).with_context(|| format!("creating {cache:?}"))?;
    private_staging_in(cache)
}

pub(crate) fn private_staging_in(directory: &Path) -> Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("brahmin-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    builder
        .tempdir_in(directory)
        .with_context(|| format!("creating private staging directory in {directory:?}"))
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let file = File::open(path).with_context(|| format!("opening {path:?}"))?;
    serde_json::from_reader(BufReader::new(file)).with_context(|| format!("reading {path:?}"))
}

pub fn load_or_create_catalog(path: &Path) -> Result<AdminCatalog> {
    match read_json::<AdminCatalog>(path) {
        Ok(catalog) => {
            catalog.validate_mod_lists()?;
            Ok(catalog)
        }
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == ErrorKind::NotFound) =>
        {
            Ok(AdminCatalog {
                schema_version: 1,
                mods: Default::default(),
                extra_files: Default::default(),
                mod_lists: Default::default(),
                apps: Default::default(),
            })
        }
        Err(error) => Err(error),
    }
}

pub fn catalog_lock_path(path: &Path) -> PathBuf {
    let mut lock_path = path.as_os_str().to_os_string();
    lock_path.push(".lock");
    lock_path.into()
}

pub fn lock_catalog(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(catalog_lock_path(path))
        .context("opening catalog lock")?;
    file.lock().context("locking catalog")?;
    Ok(file)
}

pub fn save_catalog(path: &Path, catalog: &AdminCatalog) -> Result<()> {
    write_catalog(path, catalog, true)
}

pub fn save_new_catalog(path: &Path, catalog: &AdminCatalog) -> Result<()> {
    write_catalog(path, catalog, false)
}

fn write_catalog(path: &Path, catalog: &AdminCatalog, replace: bool) -> Result<()> {
    ensure!(
        catalog.schema_version == 1,
        "unsupported catalog schema version"
    );
    catalog.validate_mod_lists()?;
    write_json(path, catalog, replace)
}

pub fn write_json(path: &Path, data: &impl serde::Serialize, replace: bool) -> Result<()> {
    let directory = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = NamedTempFile::new_in(directory).context("creating temporary catalog")?;
    {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        serde_json::to_writer_pretty(&mut writer, data)?;
        writer.write_all(b"\n")?;
        writer.flush()?;
    }
    temporary.as_file().sync_all()?;
    if replace {
        temporary.persist(path).context("saving catalog")?;
    } else {
        temporary
            .persist_noclobber(path)
            .context("saving restored catalog")?;
    }
    File::open(directory)?.sync_all()?;
    Ok(())
}
