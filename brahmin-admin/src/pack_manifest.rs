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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Draft {
    pack_id: String,
    version: String,
    pub(crate) files: Vec<Source>,
    #[serde(default)]
    archives: ArchiveLists,
    #[serde(default)]
    nsfw_mods: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    mod_files: BTreeMap<String, Vec<String>>,
    #[serde(default, rename = "xscal")]
    _legacy_xscal: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Source {
    pub(crate) source: PathBuf,
    root: InstallRoot,
    destination: String,
}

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

pub fn print(path: &Path) -> Result<()> {
    let (manifest, _) = build(path, |_, _, _| Ok(()))?;
    serde_json::to_writer_pretty(io::stdout().lock(), &manifest)?;
    println!();
    Ok(())
}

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
    pub(crate) fn read(path: &Path) -> Result<Self> {
        crate::store::read_json(path)
    }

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
