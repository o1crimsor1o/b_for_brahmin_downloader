//! Transactional installation of an already verified curated pack.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    integrity::{HashingWriter, hash_reader},
    pack::{ArchiveLists, InstallRoot, PackFile, PackManifest},
};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::download::{destination, ensure_directory, existing_regular_file, write_json};

const STATE_DIR: &str = ".brahmin-pack";

#[derive(Default, Serialize, Deserialize)]
struct Record {
    documents: Option<PathBuf>,
    #[serde(default)]
    known_archives: ArchiveLists,
    current: Option<PackManifest>,
    undo: Option<PackManifest>,
    pending: Option<Transaction>,
}

#[derive(Serialize, Deserialize)]
struct Transaction {
    next: Option<PackManifest>,
}

pub enum Action<'a> {
    Apply {
        manifest: &'a PackManifest,
        cache: &'a Path,
    },
    Undo,
    Config(crate::pack_config::Action),
}

pub fn run(game: &Path, documents: &Path, action: Action<'_>) -> Result<()> {
    let game = game.canonicalize().context("opening the game directory")?;
    let documents = documents
        .canonicalize()
        .context("opening the Fallout 76 Documents directory")?;
    ensure!(
        game.is_dir() && documents.is_dir(),
        "select existing game and Documents directories"
    );
    ensure!(
        !game.starts_with(&documents) && !documents.starts_with(&game),
        "game and Documents directories must be separate"
    );
    let state = game.join(STATE_DIR);
    ensure_directory(&state, true)?;
    let lock_path = state.join("install.lock");
    existing_regular_file(&lock_path)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    fs2::FileExt::try_lock_exclusive(&lock).context("a pack operation is already running")?;
    let store = state.join("payloads");
    ensure_directory(&store, true)?;
    let record_path = state.join("state.json");
    let mut record: Record = if existing_regular_file(&record_path)? {
        serde_json::from_reader(File::open(&record_path)?)?
    } else {
        Record::default()
    };
    ensure!(
        record
            .documents
            .as_ref()
            .is_none_or(|previous| previous == &documents),
        "use the same Fallout 76 Documents directory as the existing pack"
    );
    record.documents = Some(documents.clone());
    let roots = [&game, &documents];
    for manifest in record.current.iter().chain(&record.undo).chain(
        record
            .pending
            .iter()
            .filter_map(|pending| pending.next.as_ref()),
    ) {
        validate(manifest)?;
    }
    if let Some(pending) = &record.pending {
        reconcile(
            roots,
            &store,
            pending.next.as_ref(),
            record.current.as_ref(),
        )
        .context("recovering the interrupted pack operation")?;
        record.pending = None;
        save(&record_path, &record)?;
    }

    if let Action::Config(action) = action {
        ensure!(
            existing_regular_file(&record_path)?,
            "install a pack before configuring it"
        );
        if let Some(previous) = &record.undo {
            remember_archives(&mut record.known_archives, &previous.archives);
        }
        return crate::pack_config::run(
            &documents,
            crate::storefront::identify(&game)
                .map_or("Fallout76Custom.ini", |game| game.storefront.config_name()),
            &record.known_archives,
            record.current.as_ref().map(|pack| &pack.archives),
            action,
        );
    }

    let next = match action {
        Action::Apply { manifest, cache } => {
            validate(manifest)?;
            ensure!(
                record
                    .current
                    .as_ref()
                    .is_none_or(|old| old.pack_id == manifest.pack_id),
                "a different pack is already installed"
            );
            if record.current.as_ref() == Some(manifest) {
                return Ok(());
            }
            for file in &manifest.files {
                let staged = store.join(&file.sha256);
                if !matches(&staged, file)? {
                    copy_verified(&cache.join(&file.sha256), &staged, file)?;
                }
            }
            Some(manifest.clone())
        }
        Action::Undo => {
            ensure!(
                record.current.is_some(),
                "there is no installed pack to undo"
            );
            record.undo.clone()
        }
        Action::Config(_) => unreachable!("configuration handled above"),
    };
    // Preflight all affected destinations and require every recovery payload.
    for (old, new) in changes(record.current.as_ref(), next.as_ref()).into_values() {
        #[cfg(not(windows))]
        if let (Some(old), Some(new)) = (old, new) {
            ensure!(
                old.destination == new.destination,
                "case-only renames require Windows"
            );
        }
        let file = old.or(new).expect("a change has a file");
        let path = target(roots, file, false)?;
        if existing_regular_file(&path)? {
            ensure!(
                old.map(|old| matches(&path, old))
                    .transpose()?
                    .unwrap_or(false),
                "existing file conflicts with the pack: {}",
                file.destination
            );
        }
        for file in old.into_iter().chain(new) {
            ensure!(
                matches(&store.join(&file.sha256), file)?,
                "missing verified recovery data for {}",
                file.destination
            );
        }
    }

    record.pending = Some(Transaction { next });
    save(&record_path, &record)?;
    let next = record
        .pending
        .as_ref()
        .and_then(|pending| pending.next.as_ref());
    if let Err(error) = reconcile(roots, &store, record.current.as_ref(), next) {
        reconcile(roots, &store, next, record.current.as_ref()).with_context(|| {
            format!("pack apply failed and recovery needs attention: {error:#}")
        })?;
        record.pending = None;
        save(&record_path, &record)?;
        return Err(error);
    }
    let next = record.pending.take().and_then(|pending| pending.next);
    for pack in record.current.iter().chain(&next) {
        remember_archives(&mut record.known_archives, &pack.archives);
    }
    record.undo = std::mem::replace(&mut record.current, next);
    save(&record_path, &record)
}

fn remember_archives(known: &mut ArchiveLists, selection: &ArchiveLists) {
    for name in selection.archive2.iter().chain(&selection.index) {
        if !known
            .index
            .iter()
            .any(|prior| prior.eq_ignore_ascii_case(name))
        {
            known.index.push(name.clone());
        }
    }
}

fn validate(manifest: &PackManifest) -> Result<()> {
    manifest.validate()?;
    let mut paths = BTreeSet::new();
    for file in &manifest.files {
        let name = file.destination.to_uppercase();
        ensure!(
            name.split('/').next() != Some(".BRAHMIN-PACK"),
            "reserved installer destination"
        );
        ensure!(
            !matches!(name.as_str(), "FALLOUT76CUSTOM.INI" | "PROJECT76CUSTOM.INI"),
            "the game INI must be handled by the config workflow"
        );
        paths.insert((file.root, name));
    }
    for (root, name) in &paths {
        for (index, _) in name.match_indices('/') {
            ensure!(
                !paths.contains(&(*root, name[..index].to_owned())),
                "file conflicts with a pack directory: {name}"
            );
        }
    }
    Ok(())
}

type Change<'a> = (Option<&'a PackFile>, Option<&'a PackFile>);

fn changes<'a>(
    old: Option<&'a PackManifest>,
    new: Option<&'a PackManifest>,
) -> BTreeMap<(InstallRoot, String), Change<'a>> {
    let mut changes = BTreeMap::<_, Change<'_>>::new();
    for file in old.into_iter().flat_map(|manifest| &manifest.files) {
        changes
            .entry((file.root, file.destination.to_uppercase()))
            .or_default()
            .0 = Some(file);
    }
    for file in new.into_iter().flat_map(|manifest| &manifest.files) {
        changes
            .entry((file.root, file.destination.to_uppercase()))
            .or_default()
            .1 = Some(file);
    }
    changes
}

fn reconcile(
    roots: [&PathBuf; 2],
    store: &Path,
    from: Option<&PackManifest>,
    to: Option<&PackManifest>,
) -> Result<()> {
    for (old, new) in changes(from, to).into_values() {
        let file = new.or(old).expect("a change has a file");
        let path = target(roots, file, false)?;
        if let Some(new) = new {
            if matches(&path, new)? {
                continue;
            }
        }
        let exists = existing_regular_file(&path)?;
        if exists {
            ensure!(
                old.map(|old| matches(&path, old))
                    .transpose()?
                    .unwrap_or(false),
                "file changed during install: {}",
                file.destination
            );
        }
        if let Some(new) = new {
            let path = target(roots, new, true)?;
            copy_verified(&store.join(&new.sha256), &path, new)?;
        } else if exists {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

fn target(roots: [&PathBuf; 2], file: &PackFile, create: bool) -> Result<PathBuf> {
    let root = match file.root {
        InstallRoot::Game => roots[0],
        InstallRoot::Documents => roots[1],
    };
    destination(root, &file.destination, create)
}

fn matches(path: &Path, file: &PackFile) -> Result<bool> {
    Ok(existing_regular_file(path)?
        && hash_reader(File::open(path)?)? == (file.sha256.clone(), file.size_bytes))
}

fn copy_verified(source: &Path, destination: &Path, file: &PackFile) -> Result<()> {
    ensure!(
        existing_regular_file(source)?,
        "missing payload for {}",
        file.destination
    );
    let mut temporary =
        NamedTempFile::new_in(destination.parent().context("destination has no parent")?)?;
    let mut writer = HashingWriter::new(temporary.as_file_mut());
    let size = io::copy(&mut File::open(source)?, &mut writer)?;
    ensure!(
        size == file.size_bytes && writer.finish() == file.sha256,
        "invalid payload for {}",
        file.destination
    );
    temporary.as_file().sync_all()?;
    temporary.persist(destination)?;
    Ok(())
}

fn save(path: &Path, record: &Record) -> Result<()> {
    write_json(
        path,
        &serde_json::to_vec(record)?,
        "saving pack recovery record",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installs_updates_recovers_and_undoes_in_fixture_directories() -> Result<()> {
        let game = tempfile::tempdir()?;
        let documents = tempfile::tempdir()?;
        let cache = tempfile::tempdir()?;
        let manifest = |version: &str, bytes: &[u8]| -> Result<PackManifest> {
            let (sha256, size_bytes) = hash_reader(bytes)?;
            fs::write(cache.path().join(&sha256), bytes)?;
            Ok(PackManifest {
                schema_version: 1,
                pack_id: "fixture".into(),
                version: version.into(),
                archives: Default::default(),
                nsfw_mods: Default::default(),
                files: vec![PackFile {
                    root: InstallRoot::Game,
                    destination: "Data/fixture.ba2".into(),
                    sha256,
                    size_bytes,
                }],
            })
        };
        let first = manifest("1", b"first")?;
        let second = manifest("2", b"second")?;
        let install = |manifest| {
            run(
                game.path(),
                documents.path(),
                Action::Apply {
                    manifest,
                    cache: cache.path(),
                },
            )
        };
        let target = game.path().join("Data/fixture.ba2");
        install(&first)?;
        assert_eq!(fs::read(&target)?, b"first");
        install(&second)?;
        assert_eq!(fs::read(&target)?, b"second");
        run(game.path(), documents.path(), Action::Undo)?;
        assert_eq!(fs::read(&target)?, b"first");

        let path = game.path().join(STATE_DIR).join("state.json");
        let mut record: Record = serde_json::from_reader(File::open(&path)?)?;
        record.pending = Some(Transaction {
            next: Some(second.clone()),
        });
        save(&path, &record)?;
        fs::write(&target, b"second")?;
        install(&first)?;
        assert_eq!(fs::read(&target)?, b"first");

        fs::write(&target, b"player edit")?;
        assert!(install(&second).is_err());
        assert_eq!(fs::read(&target)?, b"player edit");
        Ok(())
    }
}
