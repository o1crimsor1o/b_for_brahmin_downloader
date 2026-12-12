//! B-for-Brahmin app builds from the catalog's `apps`. Each build is saved into the apps folder, never the mods
//! directory, and recorded so the downloader can tell when the publisher shares a newer one.

use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::{BufReader, ErrorKind},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    backend::ProtonBackend,
    client_state::{INSTALLED_APPS_FILENAME, InstalledApp, InstalledApps},
    manifest::{App, Platform, is_relative_path},
};

use crate::download::{
    DISK_RESERVE, Progress, existing_regular_file, fetch_verified, matches_contents, matches_file,
    write_json,
};

/// Lock file that keeps two downloaders from saving apps to one folder.
const LOCK_FILENAME: &str = ".brahmin-apps.lock";

/// Result of saving an app.
pub struct AppInstalled {
    /// App name.
    pub name: String,
    /// Version that is now saved.
    pub version: String,
    /// Path of the saved build.
    pub path: PathBuf,
    /// False when the folder already had this build.
    pub downloaded: bool,
    /// The earlier build's file, removed because the new build has another name.
    pub removed: Option<String>,
}

impl fmt::Display for AppInstalled {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let verb = if self.downloaded {
            "Saved"
        } else {
            "Already saved:"
        };
        write!(
            formatter,
            "{verb} {} {} in {}",
            self.name,
            self.version,
            self.path.display()
        )?;
        if let Some(removed) = &self.removed {
            write!(formatter, " · removed the earlier {removed}")?;
        }
        Ok(())
    }
}

/// The app builds this downloader saved into `directory`. Empty when there are none yet.
///
/// # Errors
///
/// Fails when the record cannot be read or has an unknown schema version.
pub fn installed_apps(directory: &Path) -> Result<InstalledApps> {
    let path = directory.join(INSTALLED_APPS_FILENAME);
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(InstalledApps {
                schema_version: InstalledApps::SCHEMA_VERSION,
                ..InstalledApps::default()
            });
        }
        Err(error) => return Err(error).with_context(|| format!("opening {path:?}")),
    };
    let record: InstalledApps = serde_json::from_reader(BufReader::new(file))
        .with_context(|| format!("reading the saved apps record {path:?}"))?;
    ensure!(
        record.schema_version == InstalledApps::SCHEMA_VERSION,
        "unsupported saved apps record schema version {}",
        record.schema_version
    );
    Ok(record)
}

/// Downloads this platform's build of `app` into `directory` and verifies it before it replaces anything. A file
/// with the same name is replaced only if it is this app's earlier build, unchanged since it was saved.
///
/// # Errors
///
/// Fails when there is no build for this platform, another downloader uses the folder, an unrelated
/// file is in the way, space is short, or the download fails or is cancelled.
pub async fn install_app(
    backend: &impl ProtonBackend,
    link: &str,
    app: &App,
    directory: &Path,
    progress: &Progress,
) -> Result<AppInstalled> {
    let platform = Platform::current();
    let build = app
        .build(platform)
        .with_context(|| format!("{} has no {} build", app.name, platform.label()))?;
    ensure!(
        is_publishable_name(&build.filename),
        "the app file name {:?} cannot be saved",
        build.filename
    );
    fs::create_dir_all(directory).with_context(|| format!("creating {directory:?}"))?;
    let directory = directory
        .canonicalize()
        .with_context(|| format!("opening {directory:?}"))?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(LOCK_FILENAME))
        .context("opening the apps folder lock")?;
    lock.try_lock()
        .context("another downloader is saving apps to this folder")?;

    let mut record = installed_apps(&directory)?;
    let previous = record.apps.get(&app.id).cloned();
    let path = directory.join(&build.filename);
    progress.set_detail(format!("Checking {}", build.filename));
    let current = existing_regular_file(&path)? && matches_file(&path, build)?;
    if !current {
        if existing_regular_file(&path)? {
            let earlier_build = match &previous {
                Some(previous) if previous.filename == build.filename => {
                    matches_contents(&path, &previous.sha256, previous.size_bytes)?
                }
                _ => false,
            };
            ensure!(
                earlier_build,
                "{path:?} already exists and is not the build this downloader saved. Move or rename it, then download again."
            );
        }
        let available =
            fs2::available_space(&directory).context("checking available disk space")?;
        let needed = build.size_bytes.saturating_add(DISK_RESERVE);
        ensure!(
            available >= needed,
            "{} requires {needed} bytes of free space; {available} bytes are available",
            app.name
        );
        progress.start_total(build.size_bytes);
        let temporary =
            fetch_verified(backend, link, build, progress, &directory, &app.version).await?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            temporary
                .as_file()
                .set_permissions(fs::Permissions::from_mode(0o755))
                .context("making the app executable")?;
        }
        temporary.persist(&path).with_context(|| {
            format!(
                "saving {path:?}. If {} is running, close it and try again",
                app.name
            )
        })?;
    }

    let mut removed = None;
    if let Some(previous) = &previous
        && previous.filename != build.filename
        && is_publishable_name(&previous.filename)
    {
        let old = directory.join(&previous.filename);
        if existing_regular_file(&old)?
            && matches_contents(&old, &previous.sha256, previous.size_bytes)?
        {
            fs::remove_file(&old).with_context(|| format!("removing {old:?}"))?;
            removed = Some(previous.filename.clone());
        }
    }
    record.apps.insert(
        app.id.clone(),
        InstalledApp {
            version: app.version.clone(),
            filename: build.filename.clone(),
            sha256: build.sha256.to_ascii_lowercase(),
            size_bytes: build.size_bytes,
        },
    );
    write_json(
        &directory.join(INSTALLED_APPS_FILENAME),
        &serde_json::to_vec_pretty(&record)?,
        "saving the saved apps record",
    )?;
    Ok(AppInstalled {
        name: app.name.clone(),
        version: app.version.clone(),
        path,
        downloaded: !current,
        removed,
    })
}

/// One file name that cannot reach outside the apps folder or replace the downloader's own files.
fn is_publishable_name(filename: &str) -> bool {
    is_relative_path(filename)
        && !filename.contains('/')
        && !filename.to_ascii_lowercase().starts_with(".brahmin-apps")
}
