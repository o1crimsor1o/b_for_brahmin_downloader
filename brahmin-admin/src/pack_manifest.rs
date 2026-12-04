use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{self, BufReader},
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
    let mut draft: Draft = serde_json::from_reader(BufReader::new(File::open(path)?))?;
    let parent = path.parent().unwrap_or(Path::new("."));
    let files = draft
        .files
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            checking(index + 1, draft.files.len(), &entry.destination)?;
            let source = parent.join(&entry.source);
            let mut options = OpenOptions::new();
            options.read(true);
            #[cfg(target_os = "linux")]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            }
            let file = options
                .open(&source)
                .with_context(|| format!("opening {source:?}"))?;
            ensure!(
                file.metadata()?.is_file(),
                "source {source:?} must be a regular file"
            );
            let (sha256, size_bytes) = hash_reader(file)?;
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
        pack_id: draft.pack_id.clone(),
        version: draft.version.clone(),
        files,
        archives: std::mem::take(&mut draft.archives),
        nsfw_mods: std::mem::take(&mut draft.nsfw_mods),
        mod_files: std::mem::take(&mut draft.mod_files),
        legacy_xscal: (),
    };
    manifest.validate()?;
    Ok((manifest, draft))
}
