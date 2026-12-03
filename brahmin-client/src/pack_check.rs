use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    backend::{ProtonBackend, PublicLinkBackend},
    integrity::{HashingWriter, hash_reader},
    pack::PackManifest,
    release::{CURRENT_RELEASE_PATH, CurrentRelease, ReleaseState, SignedRelease},
    share_settings::ShareAccess,
};
use tempfile::NamedTempFile;

use crate::pack_install::{self, ConfigPolicy, InstallPreview};

#[cfg(feature = "gui")]
pub struct InstallOffer {
    pub review: InstallPreview,
    pub download_bytes: u64,
}

pub enum InstallMode<'a> {
    #[cfg(feature = "gui")]
    Preview(std::sync::mpsc::Sender<InstallOffer>),
    Apply {
        configs: ConfigPolicy,
        reviewed: Option<&'a InstallPreview>,
    },
}

pub(crate) fn share_access() -> ShareAccess {
    match option_env!("BRAHMIN_INSTALLER_VIEWER_LINK") {
        Some(link) => ShareAccess {
            link: link.into(),
            password: String::new(),
        },
        None => ShareAccess::from_env(),
    }
}

pub async fn run(
    pack: &str,
    key: &str,
    state: &Path,
    cache: Option<&Path>,
    install: Option<(&Path, &Path, InstallMode<'_>)>,
    selection: Option<&std::collections::BTreeSet<String>>,
    optional: Option<std::sync::mpsc::Sender<Vec<String>>>,
) -> Result<()> {
    let access = share_access();
    access.validate("Set BRAHMIN_SHARE_URL to the pack's Viewer link.")?;
    let backend = PublicLinkBackend::new(access.password());

    let mut lock_path = state.as_os_str().to_os_string();
    lock_path.push(".lock");
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    fs2::FileExt::try_lock_exclusive(&lock).context("another pack check is using this state")?;
    let previous: Option<CurrentRelease> = match fs::read(state) {
        Ok(bytes) => {
            Some(serde_json::from_slice(&bytes).context("reading previous release state")?)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let record = fetch(&backend, &access.link, CURRENT_RELEASE_PATH, 64 * 1024).await?;
    let signed: SignedRelease = serde_json::from_slice(&record)?;
    let release = signed.verify_with_hex_key(key, pack, previous.as_ref())?;

    if previous.as_ref() != Some(&release) {
        let parent = state
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut temporary = NamedTempFile::new_in(parent)?;
        serde_json::to_writer(temporary.as_file_mut(), &release)?;
        temporary.as_file().sync_all()?;
        temporary.persist(state)?;
    }

    match release.state {
        ReleaseState::Unavailable => anyhow::bail!("This pack is currently unavailable."),
        ReleaseState::Available {
            version,
            manifest_path,
            manifest_sha256,
            minimum_installer_version,
        } => {
            let current = installer_version(env!("CARGO_PKG_VERSION"))?;
            let minimum = installer_version(&minimum_installer_version)?;
            ensure!(
                current >= minimum,
                "this pack requires installer {minimum_installer_version} or newer"
            );
            let manifest = fetch(&backend, &access.link, &manifest_path, 16 * 1024 * 1024).await?;
            let (actual, _) = hash_reader(manifest.as_slice())?;
            ensure!(
                actual.eq_ignore_ascii_case(&manifest_sha256),
                "pack manifest hash mismatch"
            );
            let manifest: PackManifest = serde_json::from_slice(&manifest)?;
            manifest.validate()?;
            ensure!(
                manifest.pack_id == pack && manifest.version == version,
                "pack manifest identity does not match the release"
            );
            if let Some(optional) = optional {
                optional.send(manifest.nsfw_mods.keys().cloned().collect())?;
                return Ok(());
            }
            let manifest = manifest.select(selection.unwrap_or(&Default::default()))?;
            if let Some((game, documents, operation)) = install {
                let (send, receive) = std::sync::mpsc::channel();
                pack_install::run(
                    game,
                    documents,
                    pack_install::Action::Preview {
                        manifest: &manifest,
                        output: send,
                    },
                )?;
                let review = receive.recv()?;
                let cache = cache.context("Choose a download cache directory.")?;
                match operation {
                    #[cfg(feature = "gui")]
                    InstallMode::Preview(output) => {
                        let download_bytes = if review.up_to_date || !review.conflicts.is_empty() {
                            0
                        } else {
                            let bytes = check_cache(&manifest, cache)?;
                            review.check_download_space(game, documents, cache, bytes)?;
                            bytes
                        };
                        output.send(InstallOffer {
                            review,
                            download_bytes,
                        })?;
                        return Ok(());
                    }
                    InstallMode::Apply { configs, reviewed } => {
                        ensure!(
                            reviewed.is_none_or(|approved| approved == &review),
                            "The pack or local files changed. Check the current pack again."
                        );
                        ensure!(
                            review.conflicts.is_empty(),
                            "Move the conflicting files out of the install folders, then check the pack again: {}",
                            review.conflicts.join(", ")
                        );
                        if review.up_to_date {
                            println!("Pack is up to date.");
                            return Ok(());
                        }
                        let download_bytes = check_cache(&manifest, cache)?;
                        review.check_download_space(game, documents, cache, download_bytes)?;
                        stage_payloads(&backend, &access.link, &manifest, cache).await?;
                        pack_install::run(
                            game,
                            documents,
                            pack_install::Action::Apply {
                                manifest: &manifest,
                                cache,
                                configs,
                                reviewed: Some(&review),
                            },
                        )?;
                        println!("Pack files installed.");
                    }
                }
            } else if let Some(cache) = cache {
                stage_payloads(&backend, &access.link, &manifest, cache).await?;
            }
            println!(
                "Verified pack {version}, publication {}.",
                release.publication
            );
        }
    }
    Ok(())
}

fn installer_version(value: &str) -> Result<(u64, u64, u64)> {
    let parts: Vec<_> = value.split('.').collect();
    let [major, minor, patch] = parts.as_slice() else {
        anyhow::bail!("installer versions must use major.minor.patch");
    };
    Ok((major.parse()?, minor.parse()?, patch.parse()?))
}

async fn fetch(
    backend: &impl ProtonBackend,
    share: &str,
    path: &str,
    limit: usize,
) -> Result<Vec<u8>> {
    let mut bytes = MetadataBuffer {
        bytes: Vec::new(),
        limit,
    };
    backend
        .download_file_stream(share, path, &mut bytes, None)
        .await?;
    Ok(bytes.bytes)
}

struct MetadataBuffer {
    bytes: Vec<u8>,
    limit: usize,
}

impl Write for MetadataBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.bytes.len() {
            return Err(io::Error::other("pack metadata exceeds its size limit"));
        }
        self.bytes.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn check_cache(manifest: &PackManifest, cache: &Path) -> Result<u64> {
    use std::fs::File;
    fs::create_dir_all(cache).context("Creating the download cache")?;
    let mut needed = std::collections::BTreeMap::new();
    for file in &manifest.files {
        let path = cache.join(&file.sha256);
        if !needed.contains_key(&file.sha256)
            && !(crate::download::existing_regular_file(&path)?
                && hash_reader(File::open(path)?)? == (file.sha256.clone(), file.size_bytes))
        {
            needed.insert(file.sha256.clone(), file.size_bytes);
        }
    }
    let required = pack_install::bytes_required(needed.into_values().map(Ok))?;
    if required > 0 {
        NamedTempFile::new_in(cache)
            .context("Cannot write to the download cache. Check its permissions.")?;
    }
    pack_install::check_space(cache, required, "download cache drive")?;
    Ok(required)
}

/// Stage content by its hash in the download cache.
async fn stage_payloads(
    backend: &impl ProtonBackend,
    link: &str,
    manifest: &PackManifest,
    cache: &Path,
) -> Result<()> {
    use std::{collections::BTreeSet, fs::File};
    check_cache(manifest, cache)?;
    let mut seen = BTreeSet::new();
    for file in &manifest.files {
        if !seen.insert(&file.sha256) {
            continue;
        }
        let destination = cache.join(&file.sha256);
        if let Ok(existing) = File::open(&destination)
            && hash_reader(existing)? == (file.sha256.clone(), file.size_bytes)
        {
            continue;
        }
        let mut temporary = NamedTempFile::new_in(cache)?;
        let mut writer = HashingWriter::new(temporary.as_file_mut());
        let mut remaining = file.size_bytes;
        let mut limit = |size: usize| -> io::Result<()> {
            remaining = remaining
                .checked_sub(size as u64)
                .ok_or_else(|| io::Error::other("pack payload exceeds its declared size"))?;
            Ok(())
        };
        backend
            .download_file_stream(link, &file.payload_path(), &mut writer, Some(&mut limit))
            .await?;
        writer.flush()?;
        ensure!(
            remaining == 0 && writer.finish() == file.sha256,
            "pack payload verification failed: {}",
            file.destination
        );
        temporary.as_file().sync_all()?;
        temporary.persist(destination)?;
    }
    Ok(())
}
