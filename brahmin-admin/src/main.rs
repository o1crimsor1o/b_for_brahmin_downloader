mod backup;
mod drive;
mod extra;
mod plan;
mod publish;
mod selection;
#[cfg(any(feature = "tui", feature = "gui"))]
mod sharing;
mod snapshot;
mod store;

use std::{env, ffi::OsString, path::Path};

use anyhow::{Context, Result, bail, ensure};
use brahmin_core::{catalog::BrahminExport, manifest::is_relative_path};

const HELP: &str = "Usage:
  brahmin-admin --version
  brahmin-admin tui <catalog.json> <mod-directory>
  brahmin-admin gui <catalog.json> <mod-directory>
  brahmin-admin extra-set <catalog.json> <mod-directory> [<relative-file> ...]
  brahmin-admin publish-extra <catalog.json> <mod-directory> <shared-drive-root>
  brahmin-admin import <catalog.json> <export.json> [--root <mod-directory>] [--apply]
  brahmin-admin generate-json <catalog.json> <mod-directory>
  brahmin-admin publish <catalog.json> <mod-directory> <shared-drive-root>
  brahmin-admin plan <catalog.json> <mod-directory> [<published-manifest.json>]
  brahmin-admin publish-initial <catalog.json> <mod-directory> <shared-drive-root> <UTC-timestamp>
  brahmin-admin backup <catalog.json> <shared-drive-root> [<private-drive-directory>]
  brahmin-admin restore <new-catalog.json> <shared-drive-root> [<private-drive-directory>]

Import previews changes by default. Backup and restore use the authenticated Proton Drive CLI.
The default backup directory is /my-files/Fallout76_Private_Archive.";

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let mut args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() == 2
        && let Some(interface) = env::current_exe()
            .ok()
            .as_deref()
            .and_then(Path::file_stem)
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix("brahmin-admin-"))
            .filter(|name| matches!(*name, "gui" | "tui"))
    {
        args.insert(0, interface.into());
    }
    let Some((command, args)) = args.split_first() else {
        println!("{HELP}");
        return Ok(());
    };
    match command.to_str() {
        Some("--help" | "-h") => println!("{HELP}"),
        Some("--version" | "-V") => println!("brahmin-admin {}", env!("CARGO_PKG_VERSION")),
        #[cfg(feature = "tui")]
        Some("tui") => {
            let [catalog, mods] = args else {
                bail!("{HELP}");
            };
            sharing::tui(Path::new(catalog), Path::new(mods))?;
        }
        #[cfg(feature = "gui")]
        Some("gui") => {
            let [catalog, mods] = args else {
                bail!("{HELP}");
            };
            sharing::gui(Path::new(catalog), Path::new(mods))?;
        }
        #[cfg(not(feature = "tui"))]
        Some("tui") => bail!("this build does not include the TUI"),
        #[cfg(not(feature = "gui"))]
        Some("gui") => bail!("this build does not include the GUI"),
        Some("extra-set") => {
            let [catalog, mods, names @ ..] = args else {
                bail!("{HELP}");
            };
            let selected = names
                .iter()
                .map(|name| {
                    name.to_str()
                        .map(str::to_owned)
                        .context("extra filename must be Unicode")
                })
                .collect::<Result<_>>()?;
            extra::save_selection(Path::new(catalog), Path::new(mods), &selected)?;
        }
        Some("publish-extra") => {
            let [catalog, mods, shared] = args else {
                bail!("{HELP}");
            };
            let catalog = store::read_json(Path::new(catalog))?;
            publish::extras(
                &catalog,
                Path::new(mods),
                shared.to_str().context("shared root must be Unicode")?,
            )
            .await?;
        }
        Some("import") => import(args)?,
        Some("generate-json") => {
            let [catalog, root] = args else {
                bail!("{HELP}");
            };
            let output = selection::export_manifest(Path::new(catalog), Path::new(root))?;
            println!("Saved {}", output.display());
        }
        Some("publish") => {
            let [catalog, root, shared] = args else {
                bail!("{HELP}");
            };
            let catalog = store::read_json(Path::new(catalog))?;
            publish::selected(
                &catalog,
                Path::new(root),
                shared.to_str().context("shared root must be Unicode")?,
            )
            .await?;
            println!("Upload verified and public JSON published.");
        }
        Some("plan") => {
            let (catalog, root, previous) = match args {
                [catalog, root] => (catalog, root, None),
                [catalog, root, previous] => (catalog, root, Some(previous)),
                _ => bail!("{HELP}"),
            };
            let catalog = store::read_json(Path::new(catalog))?;
            let previous = previous
                .map(|path| store::read_json(Path::new(path)))
                .transpose()?;
            plan::show(&catalog, Path::new(root), previous)?;
        }
        Some("publish-initial") => {
            let [catalog, root, shared, timestamp] = args else {
                bail!("{HELP}");
            };
            let catalog = store::read_json(Path::new(catalog))?;
            publish::initial(
                &catalog,
                Path::new(root),
                shared.to_str().context("shared root must be Unicode")?,
                timestamp.to_str().context("timestamp must be Unicode")?,
            )
            .await?;
            println!("Upload verified and public JSON published.");
        }
        Some(command @ ("backup" | "restore")) => {
            let (catalog, shared, private) = match args {
                [catalog, shared] => (catalog, shared, backup::DEFAULT_PRIVATE_DIR),
                [catalog, shared, private] => (
                    catalog,
                    shared,
                    private
                        .to_str()
                        .context("private directory must be Unicode")?,
                ),
                _ => bail!("{HELP}"),
            };
            let catalog = Path::new(catalog);
            let shared = shared.to_str().context("shared root must be Unicode")?;
            if command == "backup" {
                backup::upload(catalog, shared, private).await?;
            } else {
                backup::restore(catalog, shared, private).await?;
            }
        }
        _ => bail!("{HELP}"),
    }
    Ok(())
}

fn import(args: &[OsString]) -> Result<()> {
    let [catalog, export, options @ ..] = args else {
        bail!("{HELP}");
    };
    let mut options = options;
    let mut apply = false;
    let mut root = None;
    while !options.is_empty() {
        match options {
            [flag, rest @ ..] if flag == "--apply" && !apply => {
                apply = true;
                options = rest;
            }
            [flag, value, rest @ ..] if flag == "--root" && root.is_none() => {
                root = Some(Path::new(value));
                options = rest;
            }
            _ => bail!("{HELP}"),
        }
    }

    let catalog_path = Path::new(catalog);
    let _lock = apply
        .then(|| store::lock_catalog(catalog_path))
        .transpose()?;
    let catalog = store::load_or_create_catalog(catalog_path)?;
    let export: BrahminExport = store::read_json(Path::new(export))?;
    let preview = export.preview_import(&catalog, root)?;
    println!(
        "{} added, {} updated, {} unchanged, {} missing files",
        preview.added.len(),
        preview.updated.len(),
        preview.unchanged.len(),
        preview.missing_files.len()
    );
    for id in &preview.added {
        println!("  Added {id:?}");
    }
    for id in &preview.updated {
        println!("  Updated {id:?}");
    }
    for (id, file) in &preview.missing_files {
        println!("  Missing {file:?} in {id:?}");
    }
    for (id, file) in &preview.skipped_archives {
        println!("  Skipped base archive {file:?} in {id:?}");
    }
    for (id, matches) in &preview.match_suggestions {
        println!("  Possible existing matches for {id:?}: {matches:?}");
    }

    let validation = preview.validate_shared_destinations();
    if apply {
        ensure!(
            preview.match_suggestions.is_empty(),
            "resolve possible duplicate catalog entries before applying"
        );
        ensure!(
            preview.missing_files.is_empty(),
            "resolve missing files before applying"
        );
        validation?;
        store::save_catalog(catalog_path, &preview.catalog)?;
        println!("Saved {}", catalog_path.display());
    } else if let Err(error) = validation {
        println!("  Shared file conflict: {error}");
    }
    Ok(())
}

fn drive_path(path: &str) -> Result<String> {
    let relative = path
        .strip_prefix('/')
        .context("expected an absolute Proton Drive path")?;
    ensure!(
        is_relative_path(relative),
        "invalid Proton Drive path {path:?}"
    );
    Ok(path.to_lowercase())
}
