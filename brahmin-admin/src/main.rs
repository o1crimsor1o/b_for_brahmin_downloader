mod drive;
mod plan;
mod publish;
mod store;

use std::{env, ffi::OsString, path::Path};

use anyhow::{Context, Result, bail, ensure};
use brahmin_core::{
    backend::{ConflictStrategy, ProtonBackend},
    catalog::{AdminCatalog, BrahminExport},
    manifest::is_relative_path,
};

const HELP: &str = "Usage:
  brahmin-admin import <catalog.json> <export.json> [--root <mod-directory>] [--apply]
  brahmin-admin plan <catalog.json> <mod-directory> [<published-manifest.json>]
  brahmin-admin publish-initial <catalog.json> <mod-directory> <shared-drive-root> <UTC-timestamp>
  brahmin-admin backup <catalog.json> <shared-drive-root> [<private-drive-directory>]

Import previews changes by default. Backup uses an authenticated Proton Drive CLI.
The default backup directory is /my-files/Fallout76_Private_Archive.";

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let Some((command, args)) = args.split_first() else {
        println!("{HELP}");
        return Ok(());
    };
    match command.to_str() {
        Some("--help" | "-h") => println!("{HELP}"),
        Some("import") => import(args)?,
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
        }
        Some("backup") => {
            let (catalog, shared, private) = match args {
                [catalog, shared] => (catalog, shared, "/my-files/Fallout76_Private_Archive"),
                [catalog, shared, private] => (
                    catalog,
                    shared,
                    private
                        .to_str()
                        .context("private directory must be Unicode")?,
                ),
                _ => bail!("{HELP}"),
            };
            backup(
                Path::new(catalog),
                shared.to_str().context("shared root must be Unicode")?,
                private,
            )
            .await?;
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

async fn backup(catalog: &Path, shared: &str, private: &str) -> Result<()> {
    let shared_key = drive_path(shared)?;
    let private_key = drive_path(private)?;
    let destination = format!("{private_key}/admin_catalog.json");
    ensure!(
        destination != shared_key
            && !destination
                .strip_prefix(&shared_key)
                .is_some_and(|suffix| suffix.starts_with('/')),
        "catalog backup must be outside the public share"
    );
    let catalog: AdminCatalog = store::read_json(catalog)?;
    let staging = tempfile::tempdir().context("creating private backup staging directory")?;
    let staged_catalog = staging.path().join("admin_catalog.json");
    store::save_catalog(&staged_catalog, &catalog)?;
    drive::CliBackend::new(None)
        .upload_file(&staged_catalog, private, ConflictStrategy::Replace)
        .await?;
    println!("Backed up catalog to {private}/admin_catalog.json");
    Ok(())
}
