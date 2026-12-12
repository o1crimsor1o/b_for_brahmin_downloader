//! Windows pack installer builds.
//!
//! The installer is compiled per pack, with its pack ID, public signing key, and Viewer link built
//! in. This module runs the Downloader's own `make` targets in a source checkout, so the publishing
//! machine needs the Windows cross-compile tools.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, ensure};
use brahmin_core::share_settings::ShareAccess;

/// Build output folder inside the source checkout.
const TARGET_DIR: &str = "target/pack-installers";
/// File name of the built installer.
pub const INSTALLER_EXE: &str = "brahmin-pack-installer.exe";

/// Authenticode settings. The installer is signed when all of them are set.
const SIGNING_VARIABLES: [&str; 3] = [
    "BRAHMIN_AUTHENTICODE_P12",
    "BRAHMIN_AUTHENTICODE_PASSWORD_FILE",
    "BRAHMIN_AUTHENTICODE_TIMESTAMP_URL",
];

/// Returns `BRAHMIN_INSTALLER_SOURCE`, or the nearest source checkout above the running program or
/// the current folder.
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
}

/// Returns whether a folder looks like a Downloader source checkout.
fn installer_source(folder: &Path) -> bool {
    folder.join("Makefile").is_file()
        && folder.join("scripts/sign-pack-installer.sh").is_file()
        && folder.join("brahmin-client/Cargo.toml").is_file()
}

/// Builds the installer and returns a message with its path.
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
    access.validate("Set the pack's Viewer link in Publisher Settings.")?;
    ensure!(
        access.password.is_empty(),
        "Use a Viewer link without a separate password so players can start the installer immediately"
    );
    ensure!(
        !pack.trim().is_empty() && brahmin_core::integrity::is_sha256(public_key),
        "missing pack ID or invalid public signing key"
    );
    let source = source
        .filter(|path| !path.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(default_source)
        .context("Downloader source checkout was not found")?
        .canonicalize()
        .context("opening the Downloader source checkout")?;
    ensure!(
        installer_source(&source),
        "choose a Downloader source checkout"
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
    run_make(&source, windows_task, pack, public_key, access)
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
        let message = build(
            Some(source.path()),
            "pack",
            &key,
            &access,
            Some(&destination),
        )?;
        assert!(message.contains(destination.to_str().unwrap()));
        assert_eq!(fs::read(&destination)?, b"fixture");

        fs::write(
            &makefile,
            "windows-pack-installer windows-pack-installer-signed:\n\t@false\n",
        )?;
        assert!(
            build(
                Some(source.path()),
                "pack",
                &key,
                &access,
                Some(&destination)
            )
            .is_err()
        );
        assert_eq!(fs::read(&destination)?, b"fixture");
        Ok(())
    }
}
