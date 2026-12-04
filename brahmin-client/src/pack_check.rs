use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    backend::{ProtonBackend, PublicLinkBackend, SharedPathNotFound},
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
    pub optional: Vec<String>,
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
    run_with_access(
        (pack, key),
        state,
        cache,
        install,
        selection,
        optional,
        &share_access(),
    )
    .await
}

pub async fn run_with_access(
    (pack, key): (&str, &str),
    state: &Path,
    cache: Option<&Path>,
    install: Option<(&Path, &Path, InstallMode<'_>)>,
    selection: Option<&std::collections::BTreeSet<String>>,
    optional: Option<std::sync::mpsc::Sender<Vec<String>>>,
    access: &ShareAccess,
) -> Result<()> {
    access.validate("Set BRAHMIN_SHARE_URL to the pack's Viewer link.")?;
    let backend = PublicLinkBackend::new(access.password()).with_session_reuse();
    check_release(
        &backend,
        (&access.link, pack, key),
        state,
        cache,
        install,
        selection,
        optional,
    )
    .await
}

async fn check_release(
    backend: &impl ProtonBackend,
    (link, pack, key): (&str, &str, &str),
    state: &Path,
    cache: Option<&Path>,
    install: Option<(&Path, &Path, InstallMode<'_>)>,
    selection: Option<&std::collections::BTreeSet<String>>,
    optional: Option<std::sync::mpsc::Sender<Vec<String>>>,
) -> Result<()> {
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
    let record = match fetch(backend, link, CURRENT_RELEASE_PATH, 64 * 1024).await {
        Err(error) if error.is::<SharedPathNotFound>() => {
            return Err(error.context(
                "This share has no live pack release. Build the installer from the Viewer link for the published pack.",
            ));
        }
        result => result?,
    };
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
            let manifest = fetch(backend, link, &manifest_path, 16 * 1024 * 1024).await?;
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
            #[cfg(feature = "gui")]
            let optional = manifest.nsfw_mods.keys().cloned().collect();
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
                            optional,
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
                        stage_payloads(backend, link, &manifest, cache).await?;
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
                stage_payloads(backend, link, &manifest, cache).await?;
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
    tokio::time::timeout(
        Duration::from_secs(60),
        backend.download_file_stream(share, path, &mut bytes, None),
    )
    .await
    .with_context(|| format!("Proton Drive timed out while checking {path}"))??;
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

#[cfg(all(test, feature = "gui"))]
mod tests {
    use std::{collections::BTreeMap, sync::mpsc};

    use brahmin_core::{
        backend::{RateLimiter, RemoteEntry},
        pack::{InstallRoot, PackFile},
    };

    use super::*;

    #[derive(Default)]
    struct Fixture(BTreeMap<String, Vec<u8>>);

    impl ProtonBackend for Fixture {
        async fn list_shared_folder(&self, _: &str) -> Result<Vec<RemoteEntry>> {
            Ok(Vec::new())
        }

        async fn download_file_stream(
            &self,
            _: &str,
            path: &str,
            writer: &mut dyn Write,
            limiter: Option<&mut RateLimiter<'_>>,
        ) -> Result<()> {
            let bytes = self.0.get(path).ok_or(SharedPathNotFound)?;
            if let Some(limit) = limiter {
                limit(bytes.len())?;
            }
            writer.write_all(bytes)?;
            Ok(())
        }
    }

    #[tokio::test]
    async fn live_pack_preview_and_install_respect_optional_choices() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let game = dir.path().join("game");
        let documents = dir.path().join("documents");
        let cache = dir.path().join("cache");
        let state = dir.path().join("release.json");
        fs::create_dir(&game)?;
        fs::create_dir(&documents)?;
        let mut drive = Fixture::default();
        let seed = [9; 32];
        let key = SignedRelease::public_key_for_seed(&seed);
        let pack = "fixture";
        let mut files = Vec::new();
        for (destination, bytes) in [
            ("Data/base.ba2", b"base".as_slice()),
            ("Data/optional.ba2", b"option"),
        ] {
            let (sha256, size_bytes) = hash_reader(bytes)?;
            let file = PackFile {
                root: InstallRoot::Game,
                destination: destination.into(),
                sha256,
                size_bytes,
            };
            drive.0.insert(file.payload_path(), bytes.to_vec());
            files.push(file);
        }
        let manifest = PackManifest {
            schema_version: 1,
            pack_id: pack.into(),
            version: "1".into(),
            files,
            archives: Default::default(),
            nsfw_mods: BTreeMap::from([(
                "Optional fixture".into(),
                vec!["Data/optional.ba2".into()],
            )]),
            mod_files: BTreeMap::from([(
                "Optional fixture".into(),
                vec!["Data/optional.ba2".into()],
            )]),
            legacy_xscal: (),
        };
        let manifest_bytes = serde_json::to_vec(&manifest)?;
        let (hash, _) = hash_reader(manifest_bytes.as_slice())?;
        let path = format!("pack/releases/{hash}.json");
        let release = CurrentRelease {
            pack_id: pack.into(),
            publication: 1,
            state: ReleaseState::Available {
                version: "1".into(),
                manifest_path: path.clone(),
                manifest_sha256: hash,
                minimum_installer_version: "0.32.0".into(),
            },
        };
        drive.0.insert(path, manifest_bytes);
        drive.0.insert(
            CURRENT_RELEASE_PATH.into(),
            serde_json::to_vec(&SignedRelease::sign_with_seed(&release, &seed)?)?,
        );
        let verify = ("fixture-link", pack, key.as_str());
        let (send, receive) = mpsc::channel();
        check_release(
            &drive,
            verify,
            &state,
            Some(&cache),
            Some((&game, &documents, InstallMode::Preview(send))),
            None,
            None,
        )
        .await?;
        let offer = receive.recv()?;
        assert_eq!(offer.optional, ["Optional fixture"]);
        assert_eq!(offer.download_bytes, 4);

        let apply = |review| InstallMode::Apply {
            configs: ConfigPolicy::Keep,
            reviewed: review,
        };
        check_release(
            &drive,
            verify,
            &state,
            Some(&cache),
            Some((&game, &documents, apply(Some(&offer.review)))),
            None,
            None,
        )
        .await?;
        assert_eq!(fs::read(game.join("Data/base.ba2"))?, b"base");
        let ini = documents.join("Fallout76Custom.ini");
        let original = "[Display]\nfDefaultWorldFOV=90\n";
        fs::write(&ini, original)?;
        crate::pack_gui::configure_installed_game(&game, &documents, true)?;
        assert!(fs::read_to_string(&ini)?.contains("fDefaultWorldFOV=90"));
        assert_eq!(
            fs::read_to_string(documents.join("Fallout76Custom.ini.brahmin-backup"))?,
            original
        );

        assert!(!game.join("Data/optional.ba2").exists());

        let chosen = ["Optional fixture".into()].into_iter().collect();
        check_release(
            &drive,
            verify,
            &state,
            Some(&cache),
            Some((&game, &documents, apply(None))),
            Some(&chosen),
            None,
        )
        .await?;
        assert_eq!(fs::read(game.join("Data/optional.ba2"))?, b"option");
        Ok(())
    }

    #[tokio::test]
    async fn missing_release_points_to_live_pack_setup() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let error = check_release(
            &Fixture::default(),
            ("fixture-link", "pack", "key"),
            &dir.path().join("release.json"),
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("no live pack release"));
        Ok(())
    }
}
