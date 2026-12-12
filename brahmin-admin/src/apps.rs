//! B-for-Brahmin family apps in the private catalog. Publishing uploads their builds to `apps/<sha256>/` and lists
//! them in the public catalog's `apps`.

use std::{fs::File, path::PathBuf};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    catalog::{AdminCatalog, CatalogApp, CatalogAppFile},
    integrity::hash_reader,
    manifest::{Platform, is_relative_path},
};

use crate::store;

/// Changes to one app. Fields left `None` keep their current value. A file replaces the build for its platform.
#[derive(Default)]
pub struct AppChange {
    /// Name shown to users.
    pub name: Option<String>,
    /// Version label.
    pub version: Option<String>,
    /// `Some("")` removes the URL.
    pub url: Option<String>,
    /// Platform and local path of each new build.
    pub files: Vec<(Platform, PathBuf)>,
}

/// Adds or updates an app, hashes the given builds, and marks it shared.
///
/// # Errors
///
/// Fails when the ID has an unsupported character, a new app lacks a name, version, or build, the
/// URL is not `https`, a build cannot be read, or the catalog cannot be saved.
pub fn set(catalog_path: &std::path::Path, id: &str, change: AppChange) -> Result<CatalogApp> {
    ensure!(
        !id.is_empty()
            && id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.')),
        "app ID {id:?} may only use letters, digits, '-', '_', and '.'"
    );
    let _lock = store::lock_catalog(catalog_path)?;
    let mut catalog = store::load_or_create_catalog(catalog_path)?;
    let private_catalog = catalog_path.canonicalize().ok();
    let app = apply(&mut catalog, id, change, private_catalog.as_deref())?;
    store::save_catalog(catalog_path, &catalog)?;
    Ok(app)
}

/// Applies a change to the catalog in memory and marks the app shared. `private_catalog` is the
/// catalog's own path, which is refused as a build.
///
/// # Errors
///
/// Fails for the same reasons as [`set`], apart from saving.
fn apply(
    catalog: &mut AdminCatalog,
    id: &str,
    change: AppChange,
    private_catalog: Option<&std::path::Path>,
) -> Result<CatalogApp> {
    let existing = catalog.apps.get(id).cloned();
    let name = change
        .name
        .or_else(|| existing.as_ref().map(|app| app.name.clone()))
        .filter(|name| !name.trim().is_empty())
        .with_context(|| format!("app {id:?} needs a name (--name)"))?;
    let version = change
        .version
        .or_else(|| existing.as_ref().map(|app| app.version.clone()))
        .filter(|version| !version.trim().is_empty())
        .with_context(|| format!("app {id:?} needs a version (--version)"))?;
    let url = match change.url {
        Some(url) if url.trim().is_empty() => None,
        Some(url) => {
            ensure!(
                url.starts_with("https://"),
                "app URL must start with https://"
            );
            Some(url)
        }
        None => existing.as_ref().and_then(|app| app.url.clone()),
    };
    let mut files = existing.map(|app| app.files).unwrap_or_default();
    for (platform, path) in change.files {
        let build = scan(platform, &path, private_catalog)?;
        files.retain(|file| file.platform != platform);
        files.push(build);
    }
    files.sort_by_key(|file| file.platform);
    ensure!(
        !files.is_empty(),
        "app {id:?} needs at least one build (--linux or --windows)"
    );
    let app = CatalogApp {
        name,
        version,
        url,
        shared: true,
        files,
    };
    catalog.apps.insert(id.to_owned(), app.clone());
    Ok(app)
}

/// Hashes a build and records its canonical path.
///
/// # Errors
///
/// Fails when the file cannot be read, is not a regular file, is the private catalog, or has a name
/// Windows cannot store.
fn scan(
    platform: Platform,
    path: &std::path::Path,
    private_catalog: Option<&std::path::Path>,
) -> Result<CatalogAppFile> {
    let source = path
        .canonicalize()
        .with_context(|| format!("opening app build {path:?}"))?;
    ensure!(
        source.metadata()?.is_file(),
        "app build {path:?} must be a regular file"
    );
    ensure!(
        private_catalog != Some(source.as_path()),
        "the private admin catalog cannot be shared"
    );
    let filename = source
        .file_name()
        .and_then(|name| name.to_str())
        .context("app build names must be Unicode")?
        .to_owned();
    ensure!(
        is_relative_path(&filename) && !filename.contains('/'),
        "app build name {filename:?} cannot be published"
    );
    let (sha256, size_bytes) =
        hash_reader(File::open(&source).with_context(|| format!("opening app build {source:?}"))?)
            .with_context(|| format!("hashing app build {source:?}"))?;
    Ok(CatalogAppFile {
        platform,
        filename,
        source,
        sha256,
        size_bytes,
    })
}

/// Stops publishing an app. Its entry stays, so the next publish removes it from the public catalog.
///
/// # Errors
///
/// Fails when the app is not in the catalog or the catalog cannot be saved.
pub fn unshare(catalog_path: &std::path::Path, id: &str) -> Result<()> {
    let _lock = store::lock_catalog(catalog_path)?;
    let mut catalog = store::load_or_create_catalog(catalog_path)?;
    catalog
        .apps
        .get_mut(id)
        .with_context(|| format!("app {id:?} is not in the catalog"))?
        .shared = false;
    store::save_catalog(catalog_path, &catalog)
}

/// Describes an app and its builds for the terminal.
pub fn describe(id: &str, app: &CatalogApp) -> String {
    let mut lines = vec![format!(
        "{id}: {} {}{}{}",
        app.name,
        app.version,
        app.url
            .as_deref()
            .map_or_else(String::new, |url| format!(" · {url}")),
        if app.shared { "" } else { " · not shared" }
    )];
    lines.extend(app.files.iter().map(|file| {
        format!(
            "  {:?} {} · {} bytes · {}",
            file.platform,
            file.filename,
            file.size_bytes,
            file.source.display()
        )
    }));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// Builds an empty catalog.
    fn empty() -> AdminCatalog {
        AdminCatalog {
            schema_version: 1,
            mods: BTreeMap::new(),
            mod_lists: BTreeMap::new(),
            extra_files: BTreeMap::new(),
            apps: BTreeMap::new(),
        }
    }

    /// Builds are replaced per platform, omitted fields keep their values, and incomplete or
    /// insecure changes are refused.
    #[test]
    fn sets_builds_per_platform_and_keeps_unchanged_fields() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let linux = folder.path().join("b-for-brahmin");
        let windows = folder.path().join("b-for-brahmin.exe");
        std::fs::write(&linux, b"elf")?;
        std::fs::write(&windows, b"pe")?;
        let mut catalog = empty();
        let missing = apply(
            &mut catalog,
            "b-for-brahmin",
            AppChange {
                name: Some("B for Brahmin".into()),
                files: vec![(Platform::Linux, linux.clone())],
                ..AppChange::default()
            },
            None,
        );
        assert!(missing.is_err(), "a new app needs a version");

        apply(
            &mut catalog,
            "b-for-brahmin",
            AppChange {
                name: Some("B for Brahmin".into()),
                version: Some("0.38.0".into()),
                files: vec![
                    (Platform::Windows, windows),
                    (Platform::Linux, linux.clone()),
                ],
                ..AppChange::default()
            },
            None,
        )?;
        std::fs::write(&linux, b"elf 2")?;
        let app = apply(
            &mut catalog,
            "b-for-brahmin",
            AppChange {
                version: Some("0.39.0".into()),
                files: vec![(Platform::Linux, linux)],
                ..AppChange::default()
            },
            None,
        )?;
        assert_eq!(app.name, "B for Brahmin");
        assert_eq!(app.version, "0.39.0");
        assert_eq!(
            app.files
                .iter()
                .map(|file| file.platform)
                .collect::<Vec<_>>(),
            [Platform::Linux, Platform::Windows]
        );
        assert_eq!(app.files[0].sha256, hash_reader(&b"elf 2"[..])?.0);
        assert!(
            apply(
                &mut catalog,
                "b-for-brahmin",
                AppChange {
                    url: Some("http://example.com".into()),
                    ..AppChange::default()
                },
                None,
            )
            .is_err()
        );
        Ok(())
    }
}
