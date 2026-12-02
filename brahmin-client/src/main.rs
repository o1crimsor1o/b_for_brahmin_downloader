mod download;
#[cfg(any(feature = "gui", feature = "tui"))]
mod interface;

use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use brahmin_core::{
    backend::PublicLinkBackend,
    client_state::{InstallState, InstalledMods},
    detection::detect_mod_directory,
    share_settings::ShareAccess,
};

const HELP: &str = "Usage:
  brahmin-client-gui [--mods-dir <directory>]
  brahmin-client-tui [--mods-dir <directory>]
  brahmin-client gui [--mods-dir <directory>]
  brahmin-client tui [--mods-dir <directory>]
  brahmin-client list [--mods-dir <directory>]
  brahmin-client download <mod-id> [--mods-dir <directory>]
  brahmin-client uninstall <mod-id> [<mod-id> ...] [--mods-dir <directory>]
  brahmin-client clear-kept [--mods-dir <directory>]
  brahmin-client --version

Set BRAHMIN_SHARE_URL to the full Proton Drive Viewer link.
Set BRAHMIN_SHARE_PASSWORD only if the share uses a separate password.
Without --mods-dir, the client uses the existing B-for-Brahmin library.
list marks mods this downloader installed there and those with updates.
Updating a mod removes the files its new version no longer has.
uninstall removes a mod's files. Files you changed, and files another
installed mod also uses, are kept. Uninstall works offline.";

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let mut args: Vec<_> = env::args_os().skip(1).collect();
    if (args.is_empty() || args.first().is_some_and(|flag| flag == "--mods-dir"))
        && let Some(interface) = default_interface()
    {
        args.insert(0, interface.into());
    }
    #[cfg(any(feature = "gui", feature = "tui"))]
    if let Some(command @ ("gui" | "tui")) = args.first().and_then(|arg| arg.to_str()) {
        let root = match &args[1..] {
            [] => detect_mod_directory()?,
            [flag, directory] if flag == "--mods-dir" => Some(PathBuf::from(directory)),
            _ => bail!("{HELP}"),
        };
        return match command {
            #[cfg(feature = "gui")]
            "gui" => interface::gui(root),
            #[cfg(feature = "tui")]
            "tui" => interface::tui(root),
            _ => bail!("this build does not include the {command}"),
        };
    }
    if args.first().is_some_and(|command| command == "clear-kept") {
        let root = match &args[1..] {
            [] => detected_root()?,
            [flag, directory] if flag == "--mods-dir" => PathBuf::from(directory),
            _ => bail!("{HELP}"),
        };
        println!("Deleted {}", download::clear_kept_downloads(&root)?);
        return Ok(());
    }
    if args.first().is_some_and(|command| command == "uninstall") {
        let (ids, root) = split_mods_dir(&args[1..]);
        ensure!(!ids.is_empty(), "{HELP}");
        let ids = ids
            .iter()
            .map(|id| {
                id.to_str()
                    .map(str::to_owned)
                    .context("mod ID must be Unicode")
            })
            .collect::<Result<Vec<_>>>()?;
        let root = root.map_or_else(detected_root, Ok)?;
        println!("{}", download::uninstall(&root, &ids)?);
        return Ok(());
    }
    let download = match args.as_slice() {
        [] => {
            println!("{HELP}");
            return Ok(());
        }
        [flag] if flag == "--help" || flag == "-h" => {
            println!("{HELP}");
            return Ok(());
        }
        [flag] if flag == "--version" || flag == "-V" => {
            println!("brahmin-client {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        [command] if command == "list" => None,
        [command, flag, _] if command == "list" && flag == "--mods-dir" => None,
        [command, id] if command == "download" => Some((id, None)),
        [command, id, flag, root] if command == "download" && flag == "--mods-dir" => {
            Some((id, Some(PathBuf::from(root))))
        }
        _ => bail!("{HELP}"),
    };
    let access = ShareAccess::from_env();
    access.validate("Set BRAHMIN_SHARE_URL in the shell, or use Settings in the GUI or TUI.")?;
    let link = access.link.as_str();
    let backend = PublicLinkBackend::new(access.password());
    let manifest = download::load_manifest(&backend, link).await?;
    if let Some((id, root)) = download {
        let id = id.to_str().context("mod ID must be Unicode")?;
        let entry = manifest
            .mods
            .iter()
            .find(|entry| entry.id == id)
            .context("mod ID not found in the catalog")?;
        let root = root.map_or_else(detected_root, Ok)?;
        if !entry.requires.is_empty() {
            println!(
                "Install prerequisites first if needed: {:?}",
                entry.requires
            );
        }
        let progress = download::Progress::default();
        let install = download::install(&backend, link, entry, &root, &progress);
        tokio::pin!(install);
        let result = loop {
            tokio::select! {
                result = &mut install => break result?,
                () = tokio::time::sleep(Duration::from_secs(2)) => eprintln!("{}", progress.summary()),
            }
        };
        println!("{result}");
    } else {
        let root = match split_mods_dir(&args[1..]).1 {
            Some(root) => Some(root),
            None => detect_mod_directory()?,
        };
        let installed = match &root {
            Some(root) => download::installed_mods(root)?,
            None => InstalledMods::default(),
        };
        for entry in &manifest.mods {
            let state = match installed.state(entry) {
                InstallState::NotInstalled => "",
                InstallState::Installed => "  installed",
                InstallState::UpdateAvailable => "  update available",
            };
            println!(
                "{:?}  {:?}  {:?}  ({} files){state}",
                entry.id,
                entry.name,
                entry.version,
                entry.files.len()
            );
        }
        for (id, entry) in &installed.mods {
            if manifest.mods.iter().all(|published| &published.id != id) {
                println!(
                    "{id:?}  {:?}  no longer published; uninstall {id} removes it",
                    entry.version
                );
            }
        }
    }
    Ok(())
}

fn detected_root() -> Result<PathBuf> {
    detect_mod_directory()?.context("B-for-Brahmin library was not detected; pass --mods-dir")
}

/// Splits a trailing `--mods-dir <directory>` from the other arguments.
fn split_mods_dir(args: &[OsString]) -> (&[OsString], Option<PathBuf>) {
    match args {
        [rest @ .., flag, directory] if flag == "--mods-dir" => {
            (rest, Some(PathBuf::from(directory)))
        }
        _ => (args, None),
    }
}

fn default_interface() -> Option<&'static str> {
    match (cfg!(feature = "gui"), cfg!(feature = "tui")) {
        (true, false) => Some("gui"),
        (false, true) => Some("tui"),
        (true, true) => match env::args_os()
            .next()
            .as_deref()
            .map(Path::new)
            .and_then(Path::file_stem)
            .and_then(|name| name.to_str())
        {
            Some("brahmin-client-gui") => Some("gui"),
            Some("brahmin-client-tui") => Some("tui"),
            _ if cfg!(windows) => Some("gui"),
            _ => None,
        },
        _ => None,
    }
}
