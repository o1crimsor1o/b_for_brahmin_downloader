//! Private backups of pack keys and history.
//!
//! A pack can only be updated with its signing seed, and only safely with its release history. A
//! backup holds the seed, every history file kept beside it, and the pack's settings. Treat it like
//! the seed itself.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use brahmin_core::share_settings::ShareAccess;
use serde::Serialize;

use crate::store;

/// Contents of `pack-settings.json`. The share password is left out.
#[derive(Serialize)]
struct Settings<'a> {
    /// Pack ID.
    pack_id: &'a str,
    /// Authenticated path of the pack's Drive folder.
    drive_folder: &'a str,
    /// Full Viewer link.
    viewer_link: &'a str,
    /// File name of the seed in the backup's `signing` folder.
    seed_file: &'a str,
}

/// A finished backup.
pub struct Backup {
    /// The new backup folder.
    pub folder: PathBuf,
    /// Number of release history files saved.
    pub journals: usize,
}

/// Creates a new backup folder inside `destination` while holding the seed lock.
///
/// # Errors
///
/// Fails when a setting is missing, `destination` is not a folder, or a file cannot be copied.
pub fn backup(
    seed_file: &Path,
    destination: &Path,
    pack: &str,
    root: &str,
    access: &ShareAccess,
) -> Result<Backup> {
    let _lock = store::lock_catalog(seed_file)?;
    snapshot(seed_file, destination, pack, root, access)
}

/// Backs up after a release when `BRAHMIN_PACK_BACKUP_DIR` is set, and returns a message about the
/// result.
///
/// The release is already live, so a failure becomes part of the message and not an error. The
/// publisher already holds the seed lock when this runs, so it is not taken again.
pub fn after_release(
    seed_file: &Path,
    pack: &str,
    root: &str,
    access: &ShareAccess,
) -> Option<String> {
    let destination =
        std::env::var_os("BRAHMIN_PACK_BACKUP_DIR").filter(|path| !path.is_empty())?;
    Some(
        match snapshot(seed_file, Path::new(&destination), pack, root, access) {
            Ok(backup) => summary(&backup),
            Err(error) => format!(
                "Automatic recovery backup failed: {}",
                access.redact(&format!("{error:#}"))
            ),
        },
    )
}

/// Describes a finished backup.
pub fn summary(backup: &Backup) -> String {
    if backup.journals == 0 {
        format!(
            "Recovery backup saved to {}. No release history exists for this seed yet.",
            backup.folder.display()
        )
    } else {
        format!(
            "Recovery backup saved to {} with {} release history file(s).",
            backup.folder.display(),
            backup.journals
        )
    }
}

/// Copies the seed and history to a new folder, which gets its final name only when complete.
/// Callers hold the seed lock.
///
/// # Errors
///
/// Fails for the same reasons as [`backup`].
fn snapshot(
    seed_file: &Path,
    destination: &Path,
    pack: &str,
    root: &str,
    access: &ShareAccess,
) -> Result<Backup> {
    ensure!(
        !pack.trim().is_empty() && !root.trim().is_empty(),
        "Enter the pack ID and Proton Drive folder."
    );
    access.validate("Set the pack's Viewer link before saving its recovery settings.")?;
    ensure!(
        destination.is_dir(),
        "Choose an existing private backup folder."
    );
    let seed_name = seed_file
        .file_name()
        .and_then(|name| name.to_str())
        .context("Choose a signing seed with a readable filename.")?;
    let source = seed_file
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));

    let stage = store::private_staging_in(destination)?;
    let signing = stage.path().join("signing");
    fs::create_dir(&signing)?;
    let mut seed = crate::read_pack_seed(seed_file)?;
    let saved = write_secret(&signing.join(seed_name), &mut &seed[..]);
    seed.fill(0);
    saved?;
    let prefix = format!("{seed_name}.");
    let mut journals = 0;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name();
        if is_release_history(name.to_str(), &prefix) {
            let mut options = OpenOptions::new();
            options.read(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            }
            let mut reader = options
                .open(entry.path())
                .context("opening a release history file")?;
            ensure!(
                reader.metadata()?.is_file(),
                "A release history path is not a regular file."
            );
            write_secret(&signing.join(name), &mut reader).context("saving release history")?;
            journals += 1;
        }
    }
    store::write_json(
        &stage.path().join("pack-settings.json"),
        &Settings {
            pack_id: pack,
            drive_folder: root,
            viewer_link: &access.link,
            seed_file: seed_name,
        },
        false,
    )?;
    let stamp = time::OffsetDateTime::now_utc().unix_timestamp();
    let suffix = stage
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .context("naming the recovery backup")?;
    let folder = destination.join(format!("pack-recovery-{stamp}-{suffix}"));
    fs::rename(stage.path(), &folder).context("finishing the recovery backup")?;
    Ok(Backup { folder, journals })
}

/// Returns whether a file name is `<prefix><64 hex digits>.release-history.json`.
fn is_release_history(name: Option<&str>, prefix: &str) -> bool {
    name.and_then(|name| name.strip_prefix(prefix))
        .and_then(|name| name.strip_suffix(".release-history.json"))
        .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// Writes a new file that only its owner can read.
///
/// # Errors
///
/// Fails when the file exists or cannot be written.
fn write_secret(path: &Path, reader: &mut impl io::Read) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file: File = options.open(path)?;
    io::copy(reader, &mut file)?;
    file.flush()?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each backup is a new private folder without the share password or other packs' seeds.
    #[test]
    fn saves_private_versioned_copies_without_unrelated_files_or_passwords() -> Result<()> {
        let base = tempfile::tempdir()?;
        let seed = base.path().join("pack.seed");
        write_secret(&seed, &mut &[1_u8; 32][..])?;
        let journal = format!("pack.seed.{}.release-history.json", "a".repeat(64));
        fs::write(base.path().join(&journal), b"{}")?;
        fs::write(base.path().join("other.seed"), [2_u8; 32])?;
        let destination = base.path().join("backups");
        fs::create_dir(&destination)?;
        let access = ShareAccess {
            link: "https://drive.proton.me/urls/AB12CD34EF#FixtureLink".into(),
            password: "fixture-password".into(),
        };
        let first = backup(&seed, &destination, "fixture", "/my-files/Test", &access)?;
        fs::write(base.path().join(&journal), br#"{"history":[]}"#)?;
        let second = backup(&seed, &destination, "fixture", "/my-files/Test", &access)?;
        assert_ne!(first.folder, second.folder);
        assert_eq!(first.journals, 1);
        assert_eq!(
            fs::read(first.folder.join("signing").join(&journal))?,
            b"{}"
        );
        assert_eq!(
            fs::read(second.folder.join("signing").join(&journal))?,
            br#"{"history":[]}"#
        );
        assert_eq!(
            fs::read(first.folder.join("signing/pack.seed"))?,
            [1_u8; 32]
        );
        assert!(!first.folder.join("signing/other.seed").exists());
        let settings = fs::read_to_string(first.folder.join("pack-settings.json"))?;
        assert!(settings.contains(&access.link));
        assert!(!settings.contains(&access.password));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for path in [
                first.folder.clone(),
                first.folder.join("pack-settings.json"),
                first.folder.join("signing/pack.seed"),
                first.folder.join("signing").join(&journal),
            ] {
                assert_eq!(fs::metadata(path)?.permissions().mode() & 0o077, 0);
            }
        }
        Ok(())
    }
}
