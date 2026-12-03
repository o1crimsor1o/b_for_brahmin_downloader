use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{self, BufReader, Seek},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    integrity::hash_reader,
    pack::{ArchiveLists, InstallRoot, PackFile, PackManifest, XscalBundle},
    xscal::validate_library,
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
    #[serde(default)]
    xscal: Vec<XscalBundle>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Source {
    pub(crate) source: PathBuf,
    root: InstallRoot,
    destination: String,
}

pub fn print(path: &Path) -> Result<()> {
    let (manifest, _) = build(path)?;
    serde_json::to_writer_pretty(io::stdout().lock(), &manifest)?;
    println!();
    Ok(())
}

pub(crate) fn build(path: &Path) -> Result<(PackManifest, Draft)> {
    let mut draft: Draft = serde_json::from_reader(BufReader::new(File::open(path)?))?;
    let parent = path.parent().unwrap_or(Path::new("."));
    let files = draft
        .files
        .iter()
        .map(|entry| {
            let source = parent.join(&entry.source);
            let mut options = OpenOptions::new();
            options.read(true);
            #[cfg(target_os = "linux")]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            }
            let mut file = options
                .open(&source)
                .with_context(|| format!("opening {source:?}"))?;
            ensure!(
                file.metadata()?.is_file(),
                "source {source:?} must be a regular file"
            );
            if entry.root == InstallRoot::Game {
                for build in draft
                    .xscal
                    .iter()
                    .flat_map(|bundle| &bundle.builds)
                    .filter(|build| {
                        build
                            .address_library
                            .eq_ignore_ascii_case(&entry.destination)
                    })
                {
                    validate_library(&mut file, &build.storefront, &build.executable_version)
                        .with_context(|| format!("checking xScal address library {source:?}"))?;
                    file.rewind()?;
                }
            }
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
        xscal: std::mem::take(&mut draft.xscal),
    };
    manifest.validate()?;
    manifest.validate_xscal_coverage()?;
    Ok((manifest, draft))
}
