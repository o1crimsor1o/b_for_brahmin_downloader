//! Pack manifests built from a Manager draft.
//!
//! B for Brahmin Manager writes a draft that lists local source files and where each one installs.
//! This module hashes the sources and produces the manifest that installers download.

use std::{
    collections::BTreeMap,
    fs::OpenOptions,
    io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    integrity::hash_reader,
    pack::{ArchiveLists, InstallRoot, PackFile, PackManifest},
};
use serde::Deserialize;

/// A pack draft as Manager writes it. Unknown fields are errors, so a newer draft format is never
/// half understood.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Draft {
    /// ID that ties every release of the pack together.
    pack_id: String,
    /// Version label for this release.
    version: String,
    /// Files to publish, in manifest order.
    pub(crate) files: Vec<Source>,
    /// Archives to load, by INI list.
    #[serde(default)]
    archives: ArchiveLists,
    /// Files that belong to each NSFW mod, by mod name.
    #[serde(default)]
    nsfw_mods: BTreeMap<String, Vec<String>>,
    /// Files that belong to each mod, by mod name.
    #[serde(default)]
    mod_files: BTreeMap<String, Vec<String>>,
    /// Accepts the `xscal` field of older drafts and ignores it.
    #[serde(default, rename = "xscal")]
    _legacy_xscal: Option<serde::de::IgnoredAny>,
}

/// One local file in a draft.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Source {
    /// Local path, relative to the draft's folder unless absolute.
    pub(crate) source: PathBuf,
    /// Folder the file installs below.
    root: InstallRoot,
    /// Install path below that folder.
    destination: String,
}

/// Reads a draft and returns its pack ID and install paths, without opening the sources.
///
/// # Errors
///
/// Fails when the draft is invalid or lists no files.
#[cfg(feature = "gui")]
pub(crate) fn draft_contents(path: &Path) -> Result<(String, Vec<String>)> {
    let draft: Draft = crate::store::read_json(path)?;
    anyhow::ensure!(!draft.files.is_empty(), "Pack draft contains no files.");
    let destinations = draft
        .files
        .into_iter()
        .map(|file| {
            let root = match file.root {
                InstallRoot::Game => "game",
                InstallRoot::Documents => "documents",
            };
            format!("{root}/{}", file.destination)
        })
        .collect();
    Ok((draft.pack_id, destinations))
}

/// Prints the draft's manifest as JSON.
///
/// # Errors
///
/// Fails for the same reasons as [`build`].
pub fn print(path: &Path) -> Result<()> {
    let (manifest, _) = build(path, |_, _, _| Ok(()))?;
    serde_json::to_writer_pretty(io::stdout().lock(), &manifest)?;
    println!();
    Ok(())
}

/// Hashes every source and returns the manifest with its draft.
///
/// `checking` is called with the file number, the total, and the install path before each file.
///
/// # Errors
///
/// Fails when the draft or the manifest is invalid, a source cannot be hashed, or `checking`
/// returns an error.
pub(crate) fn build(
    path: &Path,
    mut checking: impl FnMut(usize, usize, &str) -> Result<()>,
) -> Result<(PackManifest, Draft)> {
    let draft = Draft::read(path)?;
    let manifest = draft.manifest(path, |index, total, destination, source| {
        checking(index, total, destination)?;
        hash_source(source)
    })?;
    Ok((manifest, draft))
}

impl Draft {
    /// Reads a draft from disk.
    ///
    /// # Errors
    ///
    /// Fails when the file is missing or malformed.
    pub(crate) fn read(path: &Path) -> Result<Self> {
        crate::store::read_json(path)
    }

    /// Builds the manifest, using `inspect` to get each source's SHA-256 and size.
    ///
    /// `path` is the draft's own path, and `inspect` receives the file number, the total, the
    /// install path, and the source path.
    ///
    /// # Errors
    ///
    /// Fails when `inspect` fails, the draft has no files, or the manifest is invalid.
    pub(crate) fn manifest(
        &self,
        path: &Path,
        mut inspect: impl FnMut(usize, usize, &str, &Path) -> Result<(String, u64)>,
    ) -> Result<PackManifest> {
        let parent = path.parent().unwrap_or(Path::new("."));
        let files = self
            .files
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let (sha256, size_bytes) = inspect(
                    index + 1,
                    self.files.len(),
                    &entry.destination,
                    &parent.join(&entry.source),
                )?;
                Ok(PackFile {
                    root: entry.root,
                    destination: entry.destination.clone(),
                    sha256,
                    size_bytes,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        ensure!(!files.is_empty(), "pack contains no files");
        let manifest = PackManifest {
            schema_version: 1,
            pack_id: self.pack_id.clone(),
            version: self.version.clone(),
            files,
            archives: self.archives.clone(),
            nsfw_mods: self.nsfw_mods.clone(),
            mod_files: self.mod_files.clone(),
            legacy_xscal: (),
        };
        manifest.validate()?;
        Ok(manifest)
    }
}

/// Returns a source file's SHA-256 and size.
///
/// # Errors
///
/// Fails when the file is a symbolic link, is not a regular file, or cannot be read.
pub(crate) fn hash_source(source: &Path) -> Result<(String, u64)> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(source)
        .with_context(|| format!("opening {source:?}"))?;
    ensure!(
        file.metadata()?.is_file(),
        "source {source:?} must be a regular file"
    );
    Ok(hash_reader(file)?)
}
