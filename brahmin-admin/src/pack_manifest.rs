use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{self, BufReader, Read, Seek},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    integrity::hash_reader,
    pack::{ArchiveLists, InstallRoot, PackFile, PackManifest, XscalBundle},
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
                    validate_library_build(&mut file, &build.executable_version)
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
        xscal: std::mem::take(&mut draft.xscal),
    };
    manifest.validate()?;
    manifest.validate_xscal_coverage()?;
    Ok((manifest, draft))
}

fn validate_library_build(mut reader: impl Read, expected: &str) -> Result<()> {
    // xScal's v2 format stores its four little-endian runtime version fields
    // in the unencrypted 72-byte header (src/address/address_library_format.hpp).
    let mut header = [0; 72];
    reader
        .read_exact(&mut header)
        .context("truncated xScal header")?;
    ensure!(
        &header[..8] == b"XSCALAL\0" && header[8..12] == 2_u32.to_le_bytes(),
        "expected an xScal v2 address library"
    );
    let version = |offset| u16::from_le_bytes([header[offset], header[offset + 1]]);
    let actual = format!(
        "{}.{}.{}.{}",
        version(20),
        version(22),
        version(24),
        version(26)
    );
    ensure!(
        actual == expected,
        "embedded build {actual} disagrees with declared build {expected}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_embedded_build_even_when_the_mapping_looks_valid() {
        let mut header = [0; 72];
        header[..8].copy_from_slice(b"XSCALAL\0");
        header[8..12].copy_from_slice(&2_u32.to_le_bytes());
        for (bytes, component) in header[20..28].chunks_exact_mut(2).zip([1_u16, 7, 256, 11]) {
            bytes.copy_from_slice(&component.to_le_bytes());
        }
        assert!(validate_library_build(&header[..], "1.7.256.11").is_ok());
        assert!(validate_library_build(&header[..], "1.7.256.12").is_err());
        assert!(validate_library_build(&header[..28], "1.7.256.11").is_err());
        header[8] = 3;
        assert!(validate_library_build(&header[..], "1.7.256.11").is_err());
    }
}
