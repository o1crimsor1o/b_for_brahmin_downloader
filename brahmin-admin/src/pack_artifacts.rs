//! Windows pack installer builds.
//!
//! The installer is compiled per pack, with its pack ID, public signing key, and Viewer link built
//! in. This module runs the Downloader's own `make` targets in a source checkout, so the publishing
//! machine needs the Windows cross-compile tools.
//!
//! [`after_publish`] rebuilds the installer after each publish, so the saved copy always matches the
//! checkout and the pack's current settings. The checkout of the last successful build is
//! remembered, because an installed Publisher has none near it.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, ensure};
use brahmin_core::{manifest::is_relative_path, share_settings::ShareAccess};

/// Build output folder inside the source checkout.
const TARGET_DIR: &str = "target/pack-installers";
/// Folder inside the source checkout for the installers built after a publish, one folder per pack.
const READY_DIR: &str = "target/pack-installers/ready-to-share";
/// File in Publisher's data folder with the checkout of the last successful build.
const SOURCE_FILE: &str = "installer-source.json";
/// File name of the built installer.
pub const INSTALLER_EXE: &str = "brahmin-pack-installer.exe";

/// Authenticode settings. The installer is signed when all of them are set.
const SIGNING_VARIABLES: [&str; 3] = [
    "BRAHMIN_AUTHENTICODE_P12",
    "BRAHMIN_AUTHENTICODE_PASSWORD_FILE",
    "BRAHMIN_AUTHENTICODE_TIMESTAMP_URL",
];

/// Returns `BRAHMIN_INSTALLER_SOURCE`, the nearest source checkout above the running program or the
/// current folder, or the checkout of the last successful build.
pub fn default_source() -> Option<PathBuf> {
    std::env::var_os("BRAHMIN_INSTALLER_SOURCE")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .into_iter()
                .chain(std::env::current_dir().ok())
                .find_map(|path| {
                    path.ancestors()
                        .find(|folder| installer_source(folder))
                        .map(Path::to_path_buf)
                })
        })
        .or_else(|| {
            // A missing or damaged file only means that there is nothing to remember.
            crate::store::read_json::<PathBuf>(&source_file()?)
                .ok()
                .filter(|folder| installer_source(folder))
        })
}

/// Returns the path of [`SOURCE_FILE`], or `None` when the platform data folder is unknown.
fn source_file() -> Option<PathBuf> {
    directories::ProjectDirs::from("org", "B-for-Brahmin", "brahmin-admin")
        .map(|dirs| dirs.data_local_dir().join(SOURCE_FILE))
}

/// Saves the checkout for later runs of [`default_source`].
///
/// # Errors
///
/// Fails when the data folder is unknown or the file cannot be written.
fn remember_source(source: &Path) -> Result<()> {
    let file = source_file().context("the user data folder is unknown")?;
    std::fs::create_dir_all(file.parent().context("missing data folder")?)?;
    crate::store::write_json(&file, &source, true)
}

/// Returns whether a folder looks like a Downloader source checkout.
fn installer_source(folder: &Path) -> bool {
    folder.join("Makefile").is_file()
        && folder.join("scripts/sign-pack-installer.sh").is_file()
        && folder.join("brahmin-client/Cargo.toml").is_file()
}

/// Builds the installer, remembers the checkout, and returns a message with the installer's path.
///
/// `source` falls back to [`default_source`]. With a `destination`, the installer is also saved
/// there. One build runs at a time per checkout.
///
/// # Errors
///
/// Fails when the Viewer link is invalid or has a separate password, the pack ID or key is invalid,
/// no checkout is found, or the build or save fails.
pub fn build(
    source: Option<&Path>,
    pack: &str,
    public_key: &str,
    access: &ShareAccess,
    destination: Option<&Path>,
) -> Result<String> {
    let source = resolve_source(source)?;
    let mut message = build_in(&source, pack, public_key, access, destination)?;
    if let Err(error) = remember_source(&source) {
        message.push_str(&format!(
            "\nCould not remember the source folder: {error:#}"
        ));
    }
    Ok(message)
}

/// Rebuilds the pack's installer after a publish and returns a message about the result.
///
/// The installer is saved in [`READY_DIR`] under the pack ID. The release is already live, so a
/// failure becomes part of the message and not an error. An earlier installer is then kept.
pub fn after_publish(
    source: Option<&Path>,
    pack: &str,
    seed_file: &Path,
    access: &ShareAccess,
) -> String {
    let result = (|| {
        let source = resolve_source(source)?;
        let destination = ready_path(&source, pack)?;
        let seed = crate::read_pack_seed(seed_file)?;
        let public_key = brahmin_core::release::SignedRelease::public_key_for_seed(&seed);
        drop(seed);
        build(Some(&source), pack, &public_key, access, Some(&destination))
    })();
    result.unwrap_or_else(|error| {
        format!(
            "The pack is published, but its Windows installer was not rebuilt: {}",
            access.redact(&format!("{error:#}"))
        )
    })
}

/// Returns where [`after_publish`] saves a pack's installer, and creates the folder.
///
/// # Errors
///
/// Fails when the pack ID cannot be used as a folder name or the folder cannot be created.
fn ready_path(source: &Path, pack: &str) -> Result<PathBuf> {
    ensure!(
        is_relative_path(pack) && !pack.contains('/'),
        "the pack ID cannot be used as a folder name"
    );
    let folder = source.join(READY_DIR).join(pack);
    std::fs::create_dir_all(&folder)?;
    Ok(folder.join(INSTALLER_EXE))
}

/// Returns the absolute path of `source`, or of [`default_source`] when it is missing or empty.
///
/// # Errors
///
/// Fails when no checkout is found or the folder is not one.
fn resolve_source(source: Option<&Path>) -> Result<PathBuf> {
    let source = source
        .filter(|path| !path.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(default_source)
        .context(
            "Downloader source checkout was not found. Choose it under Installer build settings in \
             Publisher, or set BRAHMIN_INSTALLER_SOURCE",
        )?
        .canonicalize()
        .context("opening the Downloader source checkout")?;
    ensure!(
        installer_source(&source),
        "choose a Downloader source checkout"
    );
    Ok(source)
}

/// Builds the installer in a resolved checkout and returns a message with its path.
///
/// # Errors
///
/// Fails for the same reasons as [`build`].
fn build_in(
    source: &Path,
    pack: &str,
    public_key: &str,
    access: &ShareAccess,
    destination: Option<&Path>,
) -> Result<String> {
    access.validate("Set the pack's Viewer link in Publisher Settings.")?;
    ensure!(
        access.password.is_empty(),
        "Use a Viewer link without a separate password so players can start the installer immediately"
    );
    ensure!(
        !pack.trim().is_empty() && brahmin_core::integrity::is_sha256(public_key),
        "missing pack ID or invalid public signing key"
    );
    let folder = source.join(TARGET_DIR);
    std::fs::create_dir_all(&folder)?;
    let _lock = crate::store::lock_catalog(&folder.join("build"))?;
    let signed = SIGNING_VARIABLES
        .iter()
        .all(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()));
    let windows_task = if signed {
        "windows-pack-installer-signed"
    } else {
        "windows-pack-installer"
    };
    let windows_folder = if signed {
        "windows-pack-signed"
    } else {
        "windows-pack"
    };
    run_make(source, windows_task, pack, public_key, access)
        .context("Windows installer build failed")?;
    let executable = folder.join(windows_folder).join(INSTALLER_EXE);
    ensure!(
        executable.is_file(),
        "build did not produce {INSTALLER_EXE}"
    );
    if let Some(destination) = destination {
        save_installer(&executable, destination)
            .with_context(|| format!("saving installer to {}", destination.display()))?;
    }
    let executable = destination.unwrap_or(&executable);
    let windows_label = if signed {
        "Signed Windows installer"
    } else {
        "Unsigned Windows installer"
    };
    let mut message = format!("{windows_label}: {}", executable.display());
    if !signed {
        message.push_str("\nConfigure Authenticode in Publisher to sign future installers.");
    }
    Ok(message)
}

/// Saves the installer in one step, so a failure keeps any file already at the destination.
///
/// # Errors
///
/// Fails when the copy or rename fails.
fn save_installer(source: &Path, destination: &Path) -> Result<()> {
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let staging = tempfile::NamedTempFile::new_in(parent)?;
    std::fs::copy(source, staging.path())?;
    staging.persist(destination)?;
    Ok(())
}

/// Runs a `make` target with the pack's settings in its environment.
///
/// # Errors
///
/// Fails when `make` cannot start or fails. The error ends with its last eight lines of output.
fn run_make(
    source: &Path,
    target: &str,
    pack: &str,
    key: &str,
    access: &ShareAccess,
) -> Result<()> {
    let mut make = Command::new("make");
    make.current_dir(source)
        .arg(target)
        .arg(format!("TARGET_DIR={TARGET_DIR}"))
        // The makefile takes the link from BRAHMIN_INSTALLER_VIEWER_LINK. A build script has no use
        // for the publisher's own copies.
        .env_remove("BRAHMIN_SHARE_URL")
        .env_remove("BRAHMIN_SHARE_PASSWORD");
    for (name, value) in [
        ("BRAHMIN_INSTALLER_PACK_ID", pack),
        ("BRAHMIN_INSTALLER_PUBLIC_KEY", key),
        ("BRAHMIN_INSTALLER_VIEWER_LINK", &access.link),
    ] {
        make.env(name, value);
    }
    let output = make.output().context("running make")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let mut lines: Vec<_> = stderr.lines().rev().take(8).collect();
        lines.reverse();
        anyhow::bail!("{}\n{}", output.status, lines.join("\n"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// The installer is saved where the user chose, and a failed rebuild keeps the earlier one.
    #[test]
    fn saves_installer_at_selected_path_and_preserves_it_if_rebuild_fails() -> Result<()> {
        let source = tempfile::tempdir()?;
        let export = tempfile::tempdir()?;
        let destination = export.path().join(INSTALLER_EXE);
        for folder in ["scripts", "brahmin-client"] {
            fs::create_dir(source.path().join(folder))?;
        }
        fs::write(source.path().join("scripts/sign-pack-installer.sh"), "")?;
        fs::write(source.path().join("brahmin-client/Cargo.toml"), "")?;
        let makefile = source.path().join("Makefile");
        fs::write(
            &makefile,
            r#"windows-pack-installer:
	@mkdir -p $(TARGET_DIR)/windows-pack
	@printf 'fixture' > $(TARGET_DIR)/windows-pack/brahmin-pack-installer.exe
windows-pack-installer-signed:
	@mkdir -p $(TARGET_DIR)/windows-pack-signed
	@printf 'fixture' > $(TARGET_DIR)/windows-pack-signed/brahmin-pack-installer.exe
"#,
        )?;
        let access = ShareAccess {
            link: "https://drive.proton.me/urls/TESTTOKEN#secret".into(),
            password: String::new(),
        };
        let key = brahmin_core::release::SignedRelease::public_key_for_seed(&[1; 32]);
        let message = build_in(source.path(), "pack", &key, &access, Some(&destination))?;
        assert!(message.contains(destination.to_str().unwrap()));
        assert_eq!(fs::read(&destination)?, b"fixture");

        fs::write(
            &makefile,
            "windows-pack-installer windows-pack-installer-signed:\n\t@false\n",
        )?;
        assert!(build_in(source.path(), "pack", &key, &access, Some(&destination)).is_err());
        assert_eq!(fs::read(&destination)?, b"fixture");
        Ok(())
    }

    /// Each pack gets its own installer folder, and a pack ID cannot point outside of it.
    #[test]
    fn ready_path_is_separate_per_pack_and_stays_in_the_checkout() -> Result<()> {
        let source = tempfile::tempdir()?;
        let path = ready_path(source.path(), "fallout76")?;
        assert_eq!(
            path,
            source
                .path()
                .join(READY_DIR)
                .join("fallout76")
                .join(INSTALLER_EXE)
        );
        assert!(path.parent().is_some_and(Path::is_dir));
        for pack in ["..", "../other", "/tmp/pack", "a/b", ""] {
            assert!(ready_path(source.path(), pack).is_err(), "{pack}");
        }
        Ok(())
    }

    /// The release is live when the installer is built, so a build problem is reported as text.
    #[test]
    fn after_publish_reports_a_failed_build_without_an_error() -> Result<()> {
        let empty = tempfile::tempdir()?;
        let message = after_publish(
            Some(empty.path()),
            "pack",
            &empty.path().join("missing.seed"),
            &ShareAccess::default(),
        );
        assert!(
            message.starts_with("The pack is published, but"),
            "{message}"
        );
        Ok(())
    }
}
