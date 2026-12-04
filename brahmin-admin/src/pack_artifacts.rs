use std::{
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, ensure};
use brahmin_core::share_settings::ShareAccess;

const TARGET_DIR: &str = "target/pack-installers";
const SHARE_DIR: &str = "ready-to-share";

const SIGNING_VARIABLES: [&str; 3] = [
    "BRAHMIN_AUTHENTICODE_P12",
    "BRAHMIN_AUTHENTICODE_PASSWORD_FILE",
    "BRAHMIN_AUTHENTICODE_TIMESTAMP_URL",
];

pub struct InstallerBuild {
    pub message: String,
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub folder: Option<PathBuf>,
}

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

fn installer_source(folder: &Path) -> bool {
    folder.join("Makefile").is_file()
        && folder.join("scripts/sign-pack-installer.sh").is_file()
        && folder.join("brahmin-client/Cargo.toml").is_file()
}

fn share_index(directory: &Path, link: &str) -> Result<PathBuf> {
    let (hash, _) = brahmin_core::integrity::hash_reader(link.as_bytes())?;
    Ok(directory.join(format!(".{hash}.json")))
}

fn installer_identity(pack: &str, key: &str, link: &str) -> Result<String> {
    let identity = serde_json::to_vec(&(pack, key, link))?;
    Ok(brahmin_core::integrity::hash_reader(identity.as_slice())?.0)
}

#[cfg(feature = "gui")]
pub fn find_ready(source: &Path, pack: &str, key: Option<&str>, link: &str) -> Result<PathBuf> {
    find_ready_in(&source.join(SHARE_DIR), pack, key, link)
        .or_else(|_| find_ready_in(&source.join(TARGET_DIR).join(SHARE_DIR), pack, key, link))
}

#[cfg(feature = "gui")]
fn find_ready_in(directory: &Path, pack: &str, key: Option<&str>, link: &str) -> Result<PathBuf> {
    let identity = if let Some(key) = key {
        installer_identity(pack, key, link)?
    } else {
        crate::store::read_json(&share_index(directory, link)?)
            .context("no installers have been built for this Viewer link")?
    };
    ensure!(
        brahmin_core::integrity::is_sha256(&identity),
        "invalid installer folder record"
    );
    let folder = directory.join(identity);
    ensure!(
        folder.join("brahmin-pack-installer").is_file()
            || folder.join("brahmin-pack-installer.exe").is_file(),
        "no ready-to-share files were found for this pack"
    );
    Ok(folder)
}

pub fn build(
    source: Option<&Path>,
    pack: &str,
    public_key: &str,
    access: &ShareAccess,
) -> InstallerBuild {
    let result = build_impl(source, pack, public_key, access);
    match result {
        Ok(build) => build,
        Err(error) => InstallerBuild {
            message: access.redact(&format!(
                "Installers could not be built: {error:#}. Set the Downloader source folder in Publisher or BRAHMIN_INSTALLER_SOURCE, then use Build Ready-to-Share Installers."
            )),
            folder: None,
        },
    }
}

fn build_impl(
    source: Option<&Path>,
    pack: &str,
    public_key: &str,
    access: &ShareAccess,
) -> Result<InstallerBuild> {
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
    let identity = installer_identity(pack, public_key, &access.link)?;
    let share_directory = source.join(SHARE_DIR);
    let share_folder = share_directory.join(&identity);
    std::fs::create_dir_all(&share_folder)?;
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
    let linux =
        run_make(&source, "linux-pack-installer", pack, public_key, access).and_then(|()| {
            copy_for_sharing(
                &folder,
                "linux-gui/release/brahmin-pack-installer",
                &share_folder,
            )
        });
    let windows = run_make(&source, windows_task, pack, public_key, access).and_then(|()| {
        copy_for_sharing(
            &folder,
            &format!("{windows_folder}/brahmin-pack-installer.exe"),
            &share_folder,
        )
    });

    let describe = |label: &str, result: &Result<PathBuf>| match result {
        Ok(path) => format!("{label}: {}", path.display()),
        Err(error) => access.redact(&format!("{label} build failed: {error:#}")),
    };
    let windows_label = if signed {
        "Signed Windows installer"
    } else {
        "Unsigned Windows installer"
    };
    let mut message = format!(
        "{}\n{}",
        describe("Linux installer", &linux),
        describe(windows_label, &windows)
    );
    if !signed {
        message.push_str("\nTo sign Windows builds, configure all Authenticode settings and use Build Ready-to-Share Installers.");
    }
    if linux.is_err() || windows.is_err() {
        message.push_str("\nUse Build Ready-to-Share Installers to retry.");
    }
    if (linux.is_ok() || windows.is_ok())
        && let Err(error) = share_index(&share_directory, &access.link)
            .and_then(|path| crate::store::write_json(&path, &identity, true))
    {
        message.push_str(&format!(
            "\nCould not save the installer folder for reopening: {error:#}"
        ));
    }
    Ok(InstallerBuild {
        message,
        folder: (linux.is_ok() || windows.is_ok()).then_some(share_folder),
    })
}

fn copy_for_sharing(folder: &Path, relative: &str, share_folder: &Path) -> Result<PathBuf> {
    let source = folder.join(relative);
    ensure!(source.is_file(), "build did not produce {relative}");
    let name = source
        .file_name()
        .context("installer filename is missing")?;
    let destination = share_folder.join(name);
    let staging = tempfile::NamedTempFile::new_in(share_folder)?;
    std::fs::copy(&source, staging.path())?;
    staging.persist(&destination)?;
    Ok(destination)
}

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

    #[test]
    fn reports_both_outputs_and_keeps_linux_result_if_windows_fails() -> Result<()> {
        let source = tempfile::tempdir()?;
        for folder in ["scripts", "brahmin-client"] {
            fs::create_dir(source.path().join(folder))?;
        }
        fs::write(source.path().join("scripts/sign-pack-installer.sh"), "")?;
        fs::write(source.path().join("brahmin-client/Cargo.toml"), "")?;
        let makefile = r#"linux-pack-installer:
	@mkdir -p $(TARGET_DIR)/linux-gui/release
	@touch $(TARGET_DIR)/linux-gui/release/brahmin-pack-installer
windows-pack-installer:
	@mkdir -p $(TARGET_DIR)/windows-pack
	@touch $(TARGET_DIR)/windows-pack/brahmin-pack-installer.exe
windows-pack-installer-signed:
	@mkdir -p $(TARGET_DIR)/windows-pack-signed
	@touch $(TARGET_DIR)/windows-pack-signed/brahmin-pack-installer.exe
"#;
        let path = source.path().join("Makefile");
        fs::write(&path, makefile)?;
        let access = ShareAccess {
            link: "https://drive.proton.me/urls/TESTTOKEN#secret".into(),
            password: String::new(),
        };
        let key = brahmin_core::release::SignedRelease::public_key_for_seed(&[1; 32]);
        let both = build(Some(source.path()), "pack", &key, &access);
        assert!(both.message.contains("Linux installer:"));
        assert!(both.message.contains("Windows installer:"));
        assert!(!both.message.contains("build failed"));
        let folder = both.folder.context("missing share folder")?;
        assert_eq!(
            folder.parent(),
            Some(source.path().join(SHARE_DIR).as_path())
        );
        assert!(folder.join("brahmin-pack-installer").is_file());
        assert!(folder.join("brahmin-pack-installer.exe").is_file());
        #[cfg(feature = "gui")]
        {
            assert_eq!(
                find_ready(source.path(), "pack", None, &access.link)?,
                folder
            );
            assert_eq!(
                find_ready(source.path(), "pack", Some(&key), &access.link)?,
                folder
            );
            assert!(find_ready(source.path(), "pack", None, "different link").is_err());
        }

        fs::write(
            &path,
            format!(
                "{}windows-pack-installer windows-pack-installer-signed:
	@false
",
                makefile.split("windows-pack-installer:").next().unwrap()
            ),
        )?;
        let partial = build(Some(source.path()), "pack", &key, &access);
        assert!(partial.message.contains("Linux installer:"));
        assert!(partial.message.contains("Windows installer build failed"));
        assert!(
            partial
                .message
                .contains("Build Ready-to-Share Installers to retry")
        );
        assert!(partial.folder.is_some());
        let protected = ShareAccess {
            password: "test-72V4z1Lm".into(),
            ..access.clone()
        };
        let blocked = build(Some(source.path()), "pack", &key, &protected);
        assert!(blocked.message.contains("without a separate password"));
        assert!(blocked.folder.is_none());
        #[cfg(feature = "gui")]
        {
            fs::remove_dir_all(source.path().join(TARGET_DIR))?;
            assert_eq!(
                find_ready(source.path(), "pack", None, &access.link)?,
                folder
            );
            let legacy = source.path().join(TARGET_DIR).join(SHARE_DIR);
            fs::create_dir_all(legacy.parent().context("missing legacy parent")?)?;
            fs::rename(source.path().join(SHARE_DIR), &legacy)?;
            assert_eq!(
                find_ready(source.path(), "pack", None, &access.link)?.parent(),
                Some(legacy.as_path())
            );
        }
        Ok(())
    }
}
