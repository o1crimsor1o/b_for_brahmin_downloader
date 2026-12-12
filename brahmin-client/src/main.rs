//! B for Brahmin Downloader, and the pack installer built from the same source.
//!
//! A build with the three `BRAHMIN_INSTALLER_*` values set is a pack installer for that one pack.
//! Without arguments it opens [`pack_gui`], and so does the plain Downloader. The catalog of single
//! mods opens with `catalog-gui`. Every other command runs in the terminal.
//!
//! Windows GUI builds have no console. Errors appear in a message box, and terminal commands attach
//! to the console they were started from.

#![cfg_attr(all(windows, feature = "gui"), windows_subsystem = "windows")]

mod apps;
mod cache;
mod download;
mod help;
#[cfg(feature = "gui")]
mod interface;
mod pack_check;
mod pack_config;
#[cfg(feature = "gui")]
mod pack_gui;
mod pack_install;
mod storefront;
#[cfg(feature = "gui")]
mod window;

use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use brahmin_core::{
    backend::PublicLinkBackend,
    client_state::{InstallState, InstalledApps, InstalledMods},
    detection::{default_apps_directory, detect_mod_directory},
    manifest::Platform,
    share_settings::ShareAccess,
};

/// Help text, also shown for invalid arguments.
const HELP: &str = "Usage:
  brahmin-client-gui
  brahmin-pack-installer
  brahmin-client gui
  brahmin-client catalog-gui [--mods-dir <directory>] [--apps-dir <directory>]
  brahmin-client list [--mods-dir <directory>] [--apps-dir <directory>]
  brahmin-client download <mod-id> [--mods-dir <directory>]
  brahmin-client app <app-id> [--apps-dir <directory>]
  brahmin-client uninstall <mod-id> [<mod-id> ...] [--mods-dir <directory>]
  brahmin-client clear-kept [--mods-dir <directory>]
  brahmin-client pack-help
  brahmin-client pack-gui <pack-id> <public-key-hex> <state-directory>
  brahmin-client pack-apply <manifest.json> <cache-directory> <game-directory> <fallout-documents-directory>
  brahmin-client pack-undo <game-directory> <fallout-documents-directory>
  brahmin-client pack-config <snippet|preview|check> <game-directory> <fallout-documents-directory>
  brahmin-client pack-config apply <game-directory> <fallout-documents-directory> <reviewed-config-token>
  brahmin-client pack-snippet <manifest.json>
  brahmin-client pack-config-preview <manifest.json> <Fallout76Custom.ini> [<previous-manifest.json>]
  brahmin-client pack-check <pack-id> <public-key-hex> <state-file>
  brahmin-client pack-install <pack-id> <public-key-hex> <state-file> <cache-directory> <game-directory> <fallout-documents-directory>
  brahmin-client pack-stage <pack-id> <public-key-hex> <state-file> <cache-directory>
  brahmin-client --version

If a friend sent you brahmin-pack-installer.exe, open that file and choose
Help with this pack. Run pack-help to read the same steps in a terminal.
The individual-mod catalog uses the built-in Viewer link. Set BRAHMIN_SHARE_URL to use another share.
Set BRAHMIN_SHARE_PASSWORD only if the share uses a separate password.
pack-install and pack-apply keep the optional mods that are installed. Choose them in the pack GUI.
The pack GUI can detect Steam and Xbox/Game Pass and uses each edition’s own Custom.ini.
Without --mods-dir, the client uses the existing B for Brahmin library.
list marks mods this downloader installed there and those with updates.
Updating a mod removes the files its new version no longer has.
uninstall removes a mod's files. Files you changed, and files another
installed mod also uses, are kept. Uninstall works offline.
app saves this platform's build of a B for Brahmin app in the apps folder:
--apps-dir, else BRAHMIN_APPS_DIR, else \"B-for-Brahmin apps\" in Downloads.
When the share can't be reached, list shows the last catalog it loaded.";

/// Runs the command and removes share secrets from any error. Desktop launches on Windows also show
/// the error in a message box.
///
/// # Errors
///
/// Returns the redacted error from [`run`].
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    #[cfg(all(windows, feature = "gui"))]
    let desktop = args.is_empty()
        || args.first().is_some_and(|command| {
            command == "gui"
                || command == "catalog-gui"
                || command == "pack-gui"
                || command == "--qa-root"
        });
    #[cfg(all(windows, feature = "gui"))]
    if desktop {
        let main_thread = std::thread::current().id();
        let previous_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic| {
            previous_hook(panic);
            if std::thread::current().id() == main_thread {
                show_windows_error(&redact_error(&panic.to_string()));
            }
        }));
    }
    #[cfg(all(windows, feature = "gui"))]
    if !desktop {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        // GUI launches stay console-free. Command-line calls can write to the caller's terminal.
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
    run(args).await.map_err(|error| {
        let message = redact_error(&format!("{error:#}"));
        #[cfg(all(windows, feature = "gui"))]
        if desktop {
            show_windows_error(&message);
        }
        anyhow::anyhow!("{message}")
    })
}

/// Removes the catalog's and the pack's share secrets from an error message.
fn redact_error(error: &str) -> String {
    let message = ShareAccess::for_interactive_settings().redact(error);
    pack_check::share_access().redact(&message)
}

/// Shows an error in a Windows message box and waits until it is closed.
#[cfg(all(windows, feature = "gui"))]
fn show_windows_error(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};

    let title: Vec<u16> = "B for Brahmin Downloader"
        .encode_utf16()
        .chain([0])
        .collect();
    let message: Vec<u16> = message
        .encode_utf16()
        .filter(|&unit| unit != 0)
        .chain([0])
        .collect();
    // Win32 reads these null-terminated buffers synchronously. The dialog needs no parent window.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        )
    };
}

/// Parses the arguments and runs one command.
///
/// # Errors
///
/// Fails on invalid arguments, and returns any error from the command.
async fn run(mut args: Vec<OsString>) -> Result<()> {
    if args.len() == 1 && args[0] == "pack-help" {
        help::print_pack()?;
        return Ok(());
    }
    if let [command, pack, key, state] = args.as_slice()
        && command == "pack-check"
    {
        return pack_check::run(
            pack.to_str().context("pack ID must be Unicode")?,
            key.to_str().context("public key must be Unicode")?,
            Path::new(state),
            None,
            None,
            None,
            None,
        )
        .await;
    }
    if let [command, manifest] = args.as_slice()
        && command == "pack-snippet"
    {
        let manifest: brahmin_core::pack::PackManifest =
            serde_json::from_reader(std::fs::File::open(manifest)?)?;
        manifest.validate()?;
        print!("{}", manifest.archives.snippet());
        return Ok(());
    }
    if let [command, pack, key, state, cache] = args.as_slice()
        && command == "pack-stage"
    {
        return pack_check::run(
            pack.to_str().context("pack ID must be Unicode")?,
            key.to_str().context("public key must be Unicode")?,
            Path::new(state),
            Some(Path::new(cache)),
            None,
            None,
            None,
        )
        .await;
    }
    if let [command, manifest, ini, previous @ ..] = args.as_slice()
        && command == "pack-config-preview"
    {
        use brahmin_core::pack::{ArchiveLists, PackManifest};
        let manifest: PackManifest = serde_json::from_reader(std::fs::File::open(manifest)?)?;
        manifest.validate()?;
        let previous = match previous {
            [] => ArchiveLists::default(),
            [path] => {
                let previous: PackManifest = serde_json::from_reader(std::fs::File::open(path)?)?;
                previous.validate()?;
                ensure!(
                    previous.pack_id == manifest.pack_id,
                    "previous manifest is for a different pack"
                );
                previous.archives
            }
            _ => bail!("{HELP}"),
        };
        let ini = match std::fs::read_to_string(ini) {
            Ok(ini) => ini,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error.into()),
        };
        print!(
            "{}",
            pack_config::merge(&ini, &previous, &manifest.archives)?
        );
        return Ok(());
    }
    if let [command, manifest, cache, game, documents] = args.as_slice()
        && command == "pack-apply"
    {
        let manifest: brahmin_core::pack::PackManifest =
            serde_json::from_reader(std::fs::File::open(manifest)?)?;
        let options = pack_install::installed_options(Path::new(game), &manifest)?;
        let manifest = manifest.select(&options)?;
        pack_install::run(
            Path::new(game),
            Path::new(documents),
            pack_install::Action::Apply {
                manifest: &manifest,
                cache: Path::new(cache),
                configs: pack_install::ConfigPolicy::Keep,
                reviewed: None,
            },
        )?;
        println!("Pack files installed.");
        return Ok(());
    }
    if let [command, game, documents] = args.as_slice()
        && command == "pack-undo"
    {
        pack_install::run(
            Path::new(game),
            Path::new(documents),
            pack_install::Action::Undo,
        )?;
        println!("Pack file operation undone.");
        return Ok(());
    }
    if let [command, pack, key, state, cache, game, documents] = args.as_slice()
        && command == "pack-install"
    {
        return pack_check::run(
            pack.to_str().context("pack ID must be Unicode")?,
            key.to_str().context("public key must be Unicode")?,
            Path::new(state),
            Some(Path::new(cache)),
            Some(pack_check::InstallTarget {
                game: Path::new(game),
                documents: Path::new(documents),
                mode: pack_check::InstallMode::Apply {
                    configs: pack_install::ConfigPolicy::Keep,
                    reviewed: None,
                },
                running_game: pack_install::RunningGameCheck::RequireClosed,
                activity: None,
                qa_sample: false,
                // The folder is the caller's own, and pack-stage can fill it ahead of time.
                clear_cache: false,
            }),
            None,
            None,
        )
        .await;
    }
    if let [command, operation, game, documents, extra @ ..] = args.as_slice()
        && command == "pack-config"
    {
        use pack_config::Action;
        let action = match (operation.to_str(), extra) {
            (Some("snippet"), []) => Action::Snippet,
            (Some("preview"), []) => Action::Preview,
            (Some("check"), []) => Action::Check,
            (Some("apply"), [hash]) => {
                Action::Apply(hash.to_str().context("hash must be ASCII")?.to_owned())
            }
            _ => bail!("{HELP}"),
        };
        return pack_install::run(
            Path::new(game),
            Path::new(documents),
            pack_install::Action::Config(action),
        );
    }
    #[cfg(feature = "gui")]
    if let [command, pack, key, state] = args.as_slice()
        && command == "pack-gui"
    {
        return pack_gui::run(
            pack.to_str().context("pack ID must be Unicode")?.into(),
            key.to_str().context("public key must be Unicode")?.into(),
            PathBuf::from(state),
        );
    }
    #[cfg(feature = "gui")]
    if let [flag, directory] = args.as_slice()
        && flag == "--qa-root"
    {
        let (Some(pack), Some(key), Some(_)) = (
            option_env!("BRAHMIN_INSTALLER_PACK_ID"),
            option_env!("BRAHMIN_INSTALLER_PUBLIC_KEY"),
            option_env!("BRAHMIN_INSTALLER_VIEWER_LINK"),
        ) else {
            bail!("Use the installer built for your pack with --qa-root.");
        };
        return pack_gui::run_qa(pack.into(), key.into(), Path::new(directory));
    }
    #[cfg(feature = "gui")]
    if matches!(args.as_slice(), [command] if command == "gui") || args.is_empty() {
        return open_desktop_pack();
    }
    let apps_dir = take_flag(&mut args, "--apps-dir")?;
    #[cfg(feature = "gui")]
    if args.first().is_some_and(|command| command == "catalog-gui") {
        let root = match &args[1..] {
            [] => detect_mod_directory()?,
            [flag, directory] if flag == "--mods-dir" => Some(PathBuf::from(directory)),
            _ => bail!("{HELP}"),
        };
        let apps_dir = apps_dir.or_else(default_apps_directory);
        return interface::gui(root, apps_dir);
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
        [command, _] if command == "app" => None,
        _ => bail!("{HELP}"),
    };
    let access = ShareAccess::for_interactive_settings();
    access.validate(
        "Use the built-in catalog link or set BRAHMIN_SHARE_URL to another Viewer link.",
    )?;
    let link = access.link.as_str();
    let backend = PublicLinkBackend::new(access.password());
    let listing = args.first().is_some_and(|command| command == "list");
    let manifest = match download::load_manifest(&backend, link).await {
        Ok(manifest) => {
            if let Err(error) = cache::save(link, &manifest) {
                eprintln!("Could not save the catalog for offline use: {error:#}");
            }
            manifest
        }
        Err(error) if listing => {
            let Some(saved) = cache::load(link).ok().flatten() else {
                return Err(error);
            };
            eprintln!(
                "{}
Showing the catalog saved from {}.",
                access.redact(&error.to_string()),
                saved.last_updated
            );
            saved
        }
        Err(error) => return Err(error),
    };
    let apps_dir = apps_dir
        .or_else(default_apps_directory)
        .context("the apps folder could not be determined; pass --apps-dir")?;
    if let [command, id] = args.as_slice()
        && command == "app"
    {
        let id = id.to_str().context("app ID must be Unicode")?;
        let app = manifest
            .apps
            .iter()
            .find(|app| app.id == id)
            .context("app ID not found in the catalog")?;
        let progress = download::Progress::default();
        let install = apps::install_app(&backend, link, app, &apps_dir, &progress);
        tokio::pin!(install);
        let result = loop {
            tokio::select! {
                result = &mut install => break result?,
                () = tokio::time::sleep(Duration::from_secs(2)) => eprintln!("{}", progress.summary()),
            }
        };
        println!("{result}");
        return Ok(());
    }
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
        if !manifest.apps.is_empty() {
            let saved = if apps_dir.is_dir() {
                apps::installed_apps(&apps_dir)?
            } else {
                InstalledApps::default()
            };
            println!("Apps (saved in {})", apps_dir.display());
            let platform = Platform::current();
            for app in &manifest.apps {
                let state = match app.build(platform).map(|_| saved.state(app, platform)) {
                    None => format!("  no {} build", platform.label()),
                    Some(InstallState::NotInstalled) => String::new(),
                    Some(InstallState::Installed) => "  saved".into(),
                    Some(InstallState::UpdateAvailable) => "  update available".into(),
                };
                println!("{:?}  {:?}  {:?}{state}", app.id, app.name, app.version);
            }
        }
    }
    Ok(())
}

/// Removes `flag <value>` from anywhere in `args` and returns the value.
fn take_flag(args: &mut Vec<OsString>, flag: &str) -> Result<Option<PathBuf>> {
    let Some(index) = args.iter().position(|arg| arg == flag) else {
        return Ok(None);
    };
    ensure!(index + 1 < args.len(), "{flag} needs a directory");
    let value = args.remove(index + 1);
    args.remove(index);
    Ok(Some(PathBuf::from(value)))
}

/// Returns the B for Brahmin mod library.
///
/// # Errors
///
/// Fails when the library is not found.
fn detected_root() -> Result<PathBuf> {
    detect_mod_directory()?.context("B for Brahmin library was not detected; pass --mods-dir")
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

/// Returns the folder for pack installer data.
///
/// # Errors
///
/// Fails when the folder is unknown.
#[cfg(feature = "gui")]
fn pack_desktop_data() -> Result<PathBuf> {
    brahmin_core::detection::pack_data_directory()
        .context("could not locate the pack installer's data directory")
}

/// Opens the installer for the built-in pack, else for a pack saved by an earlier version, else a
/// window that says to use the publisher's installer.
///
/// # Errors
///
/// Fails when only some of the built-in values were set, the data folder is unknown, or the window
/// cannot be opened.
#[cfg(feature = "gui")]
fn open_desktop_pack() -> Result<()> {
    match (
        option_env!("BRAHMIN_INSTALLER_PACK_ID"),
        option_env!("BRAHMIN_INSTALLER_PUBLIC_KEY"),
        option_env!("BRAHMIN_INSTALLER_VIEWER_LINK"),
    ) {
        (Some(pack), Some(key), Some(_)) => {
            let state = if cfg!(windows) {
                PathBuf::from(
                    env::var_os("LOCALAPPDATA").context("Windows Local AppData is unavailable")?,
                )
                .join("B for Brahmin")
                .join("Pack Installer")
            } else {
                pack_desktop_data()?.join("embedded")
            };
            pack_gui::run(pack.into(), key.into(), state)
        }
        (None, None, None) => {
            if let Some(directory) = brahmin_core::detection::pack_data_directory()
                && pack_gui::run_saved_pack(directory)?
            {
                return Ok(());
            }
            pack_gui::run(String::new(), String::new(), pack_desktop_data()?)
        }
        _ => bail!("The installer build must include all three pack setup values."),
    }
}
