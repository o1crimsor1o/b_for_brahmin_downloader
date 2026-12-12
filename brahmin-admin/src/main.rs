//! B for Brahmin Publisher: shares Fallout 76 mods and curated packs through Proton Drive.
//!
//! This file parses the command line and hands each command to a module. With no arguments, or with
//! exactly a catalog path and a mods folder, a build with the `gui` feature opens the desktop app
//! instead.
//!
//! Two workflows live side by side. The shared catalog runs through [`publish`], [`plan`], and
//! [`snapshot`]. Curated packs run through [`pack_publish`] and the other `pack_*` modules. Both
//! read through the public Viewer link and write through the authenticated `proton-drive` CLI in
//! [`drive`].

mod apps;
mod backup;
mod drive;
mod extra;
mod history;
#[cfg(feature = "gui")]
mod nexus_search;
mod pack_artifacts;
mod pack_manifest;
mod pack_publish;
mod pack_recovery;
#[cfg(feature = "gui")]
mod pack_release_gui;
mod plan;
#[cfg(feature = "gui")]
mod presets;
#[cfg(feature = "gui")]
mod profile_import;
mod publish;
#[cfg(feature = "gui")]
mod remote;
mod selection;
#[cfg(feature = "gui")]
mod setup;
#[cfg(feature = "gui")]
mod sharing;
mod snapshot;
mod store;

#[cfg(feature = "gui")]
use std::path::PathBuf;
use std::{env, ffi::OsString, path::Path};

use anyhow::{Context, Result, bail, ensure};
use brahmin_core::{catalog::BrahminExport, manifest::is_relative_path};
use zeroize::Zeroizing;

/// Help text, also shown for invalid arguments.
const HELP: &str = "Usage:
  brahmin-admin-gui [<catalog.json> <mod-directory>]
  brahmin-admin --version
  brahmin-admin gui [<catalog.json> <mod-directory>]
  brahmin-admin extra-set <catalog.json> <mod-directory> [<relative-file> ...]
  brahmin-admin publish-extra <catalog.json> <mod-directory> <shared-drive-root>
  brahmin-admin import <catalog.json> <export.json> [--root <mod-directory>] [--preset] [--apply]
  brahmin-admin pack-publish <draft.json> <reviewed-manifest.json> <private-seed-file> <shared-drive-root>
  brahmin-admin pack-release <history|retire> <pack-id> <private-seed-file> <shared-drive-root>
  brahmin-admin pack-release forget <pack-id> <private-seed-file> <shared-drive-root> <publication>
  brahmin-admin pack-release cleanup <pack-id> <private-seed-file> <shared-drive-root> [--trash]
  brahmin-admin pack-release rollback <pack-id> <private-seed-file> <shared-drive-root> <publication>
  brahmin-admin pack-backup <private-seed-file> <backup-folder> <pack-id> <shared-drive-root>
  brahmin-admin pack-build-installers <pack-id> <private-seed-file> [<source-checkout>]
  brahmin-admin pack-review <draft.json> <private-seed-file> <shared-drive-root>
  brahmin-admin pack-manifest <draft.json>
  brahmin-admin pack-create-seed <private-seed-file>
  brahmin-admin pack-sign <release.json> <private-seed-file>\n  brahmin-admin pack-preview <manifest.json> <verified-hashes.json>
  brahmin-admin generate-json <catalog.json> <mod-directory>
  brahmin-admin publish <catalog.json> <mod-directory> <shared-drive-root> [--dry-run]
  brahmin-admin plan <catalog.json> <mod-directory> [<published-manifest.json>]
  brahmin-admin publish-initial <catalog.json> <mod-directory> <shared-drive-root> <UTC-timestamp> [--dry-run]
  brahmin-admin catalog-history
  brahmin-admin rollback <catalog.json> <shared-drive-root> <saved-catalog-name> [--dry-run]
  brahmin-admin backup <catalog.json> <shared-drive-root> [<private-drive-directory>]
  brahmin-admin restore <new-catalog.json> <shared-drive-root> [<private-drive-directory>]
  brahmin-admin app-set <catalog.json> <app-id> [--name <name>] [--version <version>]
                [--url <https-url>] [--linux <build>] [--windows <build>]
  brahmin-admin app-unshare <catalog.json> <app-id>

GUI publishing uses Settings. For CLI publishing, set BRAHMIN_SHARE_URL
to the full Proton Drive folder Viewer link, including the # fragment.
Set BRAHMIN_SHARE_PASSWORD only if the share has a separate password.
Publishing prints every planned write first. Add --dry-run to stop there.
The public catalog follows the private catalog: unshared mods and deselected
files are removed from it. Their files stay on Drive until moved to Trash.
Before each publish, the outgoing public catalog is saved to the private
archive. catalog-history lists saved catalogs and rollback republishes one.
Set BRAHMIN_PRIVATE_DIR to change the private archive folder.

In the GUI, choose Edit mod in the Legacy Mod Catalog. Save mod updates the private catalog.

Search Nexus Mods works without a key. To use a personal Nexus Mods key,
export NEXUS_MODS_API_KEY before launching the publisher.
Search in browser opens DuckDuckGo.

Use Import profile to preview and apply a saved profile.
On the CLI, --preset adds or updates a preset in saved load order.
Import previews changes by default. Add --apply to save.
Backup and restore use the authenticated Proton Drive CLI.

app-set adds or updates a B for Brahmin family app and hashes its builds.
The next publish uploads changed builds to apps/<sha256>/ and lists the app
in the public catalog. app-unshare removes it at the next publish.
The default private archive is /my-files/Fallout76_Private_Archive.";

/// Runs the command and redacts the share's secrets from any error before it is printed.
///
/// # Errors
///
/// Returns the redacted error from [`run`].
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    run().await.map_err(|error| {
        anyhow::anyhow!(
            "{}",
            brahmin_core::share_settings::ShareAccess::from_env().redact(&format!("{error:#}"))
        )
    })
}

/// Parses the arguments and runs one command.
///
/// # Errors
///
/// Fails on unknown or malformed arguments, and returns any error from the command.
async fn run() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    #[cfg(feature = "gui")]
    let mut args = args;
    #[cfg(feature = "gui")]
    if args.is_empty()
        // Every real command that takes one value is listed here. Anything else with two words is a
        // catalog and a mods folder.
        || (args.len() == 2
            && !matches!(args[0].to_str(), Some("pack-manifest" | "pack-create-seed")))
    {
        args.insert(0, "gui".into());
    }
    let Some((command, args)) = args.split_first() else {
        println!("{HELP}");
        return Ok(());
    };
    match command.to_str() {
        Some("pack-release") => {
            use pack_publish::{CleanupMode, ReleaseAction};
            let [operation, pack, seed, root, extra @ ..] = args else {
                bail!("{HELP}")
            };
            let action = match (operation.to_str(), extra) {
                (Some("history"), []) => ReleaseAction::History,
                (Some("retire"), []) => ReleaseAction::Retire,
                (Some("forget"), [number]) => ReleaseAction::Forget(
                    number
                        .to_str()
                        .context("publication must be a number")?
                        .parse()?,
                ),
                (Some("cleanup"), []) => ReleaseAction::Cleanup(CleanupMode::Preview),
                (Some("cleanup"), [flag]) if flag == "--trash" => {
                    ReleaseAction::Cleanup(CleanupMode::Trash)
                }
                (Some("rollback"), [number]) => ReleaseAction::Rollback(
                    number
                        .to_str()
                        .context("publication must be a number")?
                        .parse()?,
                ),
                _ => bail!("{HELP}"),
            };
            let access = brahmin_core::share_settings::ShareAccess::from_env();
            let mut output = Vec::new();
            let result = pack_publish::manage(
                Path::new(seed),
                root.to_str().context("Drive path must be Unicode")?,
                pack.to_str().context("pack ID must be Unicode")?,
                action,
                &access,
                &mut output,
            )
            .await;
            print!("{}", String::from_utf8(output)?);
            result?;
        }
        Some("pack-backup") => {
            let [seed, folder, pack, root] = args else {
                bail!("{HELP}")
            };
            let access = brahmin_core::share_settings::ShareAccess::from_env();
            let saved = pack_recovery::backup(
                Path::new(seed),
                Path::new(folder),
                pack.to_str().context("Pack ID must be Unicode")?,
                root.to_str().context("Drive path must be Unicode")?,
                &access,
            )?;
            println!("{}", pack_recovery::summary(&saved));
        }
        Some("pack-build-installers") => {
            let (pack, seed, source) = match args {
                [pack, seed] => (pack, seed, None),
                [pack, seed, source] => (pack, seed, Some(Path::new(source))),
                _ => bail!("{HELP}"),
            };
            let pack = pack.to_str().context("Pack ID must be Unicode")?;
            let access = brahmin_core::share_settings::ShareAccess::from_env();
            let seed = read_pack_seed(Path::new(seed))?;
            let key = brahmin_core::release::SignedRelease::public_key_for_seed(&seed);
            drop(seed);
            pack_publish::verify_live_pack(pack, &key, &access).await?;
            let message = pack_artifacts::build(source, pack, &key, &access, None)?;
            println!("{message}");
        }
        Some("pack-review") => {
            let [draft, seed, root] = args else {
                bail!("{HELP}")
            };
            pack_publish::review(
                Path::new(draft),
                Path::new(seed),
                root.to_str().context("Drive path must be Unicode")?,
            )
            .await?;
        }
        Some("pack-publish") => {
            let [draft, reviewed, seed, root] = args else {
                bail!("{HELP}")
            };
            pack_publish::run(
                Path::new(draft),
                Path::new(reviewed),
                Path::new(seed),
                root.to_str().context("Drive path must be Unicode")?,
            )
            .await?;
        }
        Some("pack-create-seed") => {
            let [seed] = args else { bail!("{HELP}") };
            create_pack_seed(Path::new(seed))?;
            println!("Signing seed created. Keep the file private and back it up.");
        }
        Some("pack-manifest") => {
            let [draft] = args else { bail!("{HELP}") };
            pack_manifest::print(Path::new(draft))?;
        }
        Some("pack-sign") => {
            let [release, seed] = args else {
                bail!("{HELP}")
            };
            sign_pack_record(Path::new(release), Path::new(seed))?;
        }
        Some("pack-preview") => {
            let [files, verified] = args else {
                bail!("{HELP}")
            };
            preview_pack(Path::new(files), Path::new(verified)).await?;
        }
        Some("--help" | "-h") => println!("{HELP}"),
        Some("--version" | "-V") => println!("brahmin-admin {}", env!("CARGO_PKG_VERSION")),
        #[cfg(feature = "gui")]
        Some("gui") => {
            let (catalog, mods): (PathBuf, PathBuf) = match args {
                [] => (
                    "admin_catalog.json".into(),
                    brahmin_core::detection::detect_mod_directory()?.unwrap_or(env::current_dir()?),
                ),
                [catalog, mods] => (catalog.into(), mods.into()),
                _ => bail!("{HELP}"),
            };
            sharing::gui(&catalog, &mods)?;
        }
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
        Some("app-set") => {
            let [catalog, id, options @ ..] = args else {
                bail!("{HELP}");
            };
            let id = id.to_str().context("app ID must be Unicode")?;
            let app = apps::set(Path::new(catalog), id, app_change(options)?)?;
            println!("{}", apps::describe(id, &app));
        }
        Some("app-unshare") => {
            let [catalog, id] = args else {
                bail!("{HELP}");
            };
            let id = id.to_str().context("app ID must be Unicode")?;
            apps::unshare(Path::new(catalog), id)?;
            println!("{id} is no longer shared. Publish to remove it from the public catalog.");
        }
        Some("generate-json") => {
            let [catalog, root] = args else {
                bail!("{HELP}");
            };
            let output = selection::export_manifest(Path::new(catalog), Path::new(root))?;
            println!("Saved {}", output.display());
        }
        Some("publish") => {
            let (args, dry_run) = dry_run_flag(args);
            let [catalog, root, shared] = args else {
                bail!("{HELP}");
            };
            publish::selected(
                store::read_json(Path::new(catalog))?,
                Path::new(root),
                shared.to_str().context("shared root must be Unicode")?,
                dry_run,
            )
            .await?;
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
            let (args, dry_run) = dry_run_flag(args);
            let [catalog, root, shared, timestamp] = args else {
                bail!("{HELP}");
            };
            publish::initial(
                store::read_json(Path::new(catalog))?,
                Path::new(root),
                shared.to_str().context("shared root must be Unicode")?,
                timestamp.to_str().context("timestamp must be Unicode")?,
                dry_run,
            )
            .await?;
        }
        Some("catalog-history") => {
            let [] = args else {
                bail!("{HELP}");
            };
            let private = history::private_dir();
            let names = history::list(&private).await?;
            if names.is_empty() {
                println!("No saved catalogs in {private}");
            }
            for name in names {
                println!("{name}");
            }
        }
        Some("rollback") => {
            let (args, dry_run) = dry_run_flag(args);
            let [catalog, shared, name] = args else {
                bail!("{HELP}");
            };
            publish::rollback(
                store::read_json(Path::new(catalog))?,
                shared.to_str().context("shared root must be Unicode")?,
                name.to_str()
                    .context("saved catalog name must be Unicode")?,
                dry_run,
            )
            .await?;
        }
        Some(command @ ("backup" | "restore")) => {
            let (catalog, shared, private) = match args {
                [catalog, shared] => (catalog, shared, history::private_dir()),
                [catalog, shared, private] => (
                    catalog,
                    shared,
                    private
                        .to_str()
                        .context("private directory must be Unicode")?
                        .to_owned(),
                ),
                _ => bail!("{HELP}"),
            };
            let catalog = Path::new(catalog);
            let shared = shared.to_str().context("shared root must be Unicode")?;
            if command == "backup" {
                let remote = backup::upload(catalog, shared, &private).await?;
                println!("Backed up catalog to {remote}");
            } else {
                backup::restore(catalog, shared, &private).await?;
                println!("Restored catalog to {}", catalog.display());
            }
        }
        _ => bail!("{HELP}"),
    }
    Ok(())
}

/// Previews a B for Brahmin export and saves it with `--apply`.
///
/// # Errors
///
/// Fails on invalid arguments or an invalid export. With `--apply`, also fails when a file is
/// missing, a mod may be a duplicate, or shared files collide.
fn import(args: &[OsString]) -> Result<()> {
    let [catalog, export, options @ ..] = args else {
        bail!("{HELP}");
    };
    let mut options = options;
    let mut apply = false;
    let mut preset = false;
    let mut root = None;
    while !options.is_empty() {
        match options {
            [flag, rest @ ..] if flag == "--apply" && !apply => {
                apply = true;
                options = rest;
            }
            [flag, rest @ ..] if flag == "--preset" && !preset => {
                preset = true;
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
    let mut preview = export.preview_import(&catalog, root)?;
    if preset {
        let change = export.stage_profile(&mut preview)?;
        println!("Preset {:?}", change.name);
        for (index, id) in change.order.iter().enumerate() {
            println!("  {}. {}", index + 1, preview.catalog.mods[id].name);
        }
        for id in &change.removed {
            println!("  Removed from preset {id:?}");
        }
    }
    for (source, target) in &preview.matched {
        println!("  Matched {source:?} to {target:?}");
    }
    println!(
        "{} added, {} updated, {} unchanged, {} missing files",
        preview.added.len(),
        preview.updated.len(),
        preview.unchanged.len(),
        preview.missing_files.len()
    );
    if !preview.skipped_disabled.is_empty() {
        println!(
            "Skipped {} disabled mods that are not in the catalog",
            preview.skipped_disabled.len()
        );
    }
    for (id, file) in &preview.dropped_files {
        println!("  Dropped {file:?} from {id:?}: no longer in the mod library");
    }
    for id in &preview.kept_nsfw {
        println!("  Kept the NSFW mark on {id:?}");
    }
    for line in plan::unmarked_nsfw(&preview.catalog) {
        println!("{line}");
    }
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

/// Splits a trailing `--dry-run` from the arguments and returns whether it was there.
fn dry_run_flag(args: &[OsString]) -> (&[OsString], bool) {
    match args.split_last() {
        Some((flag, rest)) if flag == "--dry-run" => (rest, true),
        _ => (args, false),
    }
}

/// Checks an absolute Proton Drive path and returns it lowercased, for comparison only.
///
/// # Errors
///
/// Fails when the path is not absolute or has an unsafe component.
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

/// Parses the options of `app-set`.
///
/// # Errors
///
/// Fails when an option is unknown, has no value, or is not Unicode.
fn app_change(options: &[OsString]) -> Result<apps::AppChange> {
    let mut change = apps::AppChange::default();
    let mut options = options.iter();
    while let Some(flag) = options.next() {
        let value = options
            .next()
            .with_context(|| format!("{flag:?} needs a value\n{HELP}"))?;
        let text = || {
            value
                .to_str()
                .map(str::to_owned)
                .with_context(|| format!("{flag:?} must be Unicode"))
        };
        match flag.to_str() {
            Some("--name") => change.name = Some(text()?),
            Some("--version") => change.version = Some(text()?),
            Some("--url") => change.url = Some(text()?),
            Some("--linux") => change
                .files
                .push((brahmin_core::manifest::Platform::Linux, value.into())),
            Some("--windows") => change
                .files
                .push((brahmin_core::manifest::Platform::Windows, value.into())),
            _ => bail!("unknown option {flag:?}\n{HELP}"),
        }
    }
    Ok(change)
}

/// Read-only preview for the curated publisher prototype.
///
/// Prints how many payloads a pack would upload or reuse.
///
/// # Errors
///
/// Fails when an input file or the manifest is invalid, or the share cannot be listed.
async fn preview_pack(files: &Path, verified: &Path) -> Result<()> {
    use brahmin_core::{
        backend::{ProtonBackend, PublicLinkBackend},
        pack::{PackManifest, plan_payloads},
    };
    use std::{fs::File, io::BufReader};

    let manifest: PackManifest = serde_json::from_reader(BufReader::new(File::open(files)?))?;
    manifest.validate()?;
    let verified = serde_json::from_reader(BufReader::new(File::open(verified)?))?;
    let url = env::var("BRAHMIN_SHARE_URL").context("set BRAHMIN_SHARE_URL")?;
    let backend = PublicLinkBackend::new(env::var("BRAHMIN_SHARE_PASSWORD").ok());
    let sizes = backend
        .list_shared_folder(&url)
        .await?
        .into_iter()
        .filter_map(|entry| Some((entry.path, entry.plaintext_size?)))
        .collect();
    let plan = plan_payloads(&manifest.files, &verified, &sizes)?;
    println!(
        "{} payloads to upload, {} to reuse, {} bytes to upload",
        plan.upload.len(),
        plan.reuse.len(),
        plan.upload_bytes
    );
    Ok(())
}

/// Signs a release record and prints it as JSON.
///
/// # Errors
///
/// Fails when the record or seed is invalid.
fn sign_pack_record(release: &Path, seed: &Path) -> Result<()> {
    use brahmin_core::release::{CurrentRelease, SignedRelease};
    use std::{
        fs::File,
        io::{self, BufReader},
    };

    let release: CurrentRelease = serde_json::from_reader(BufReader::new(File::open(release)?))?;
    let seed = read_pack_seed(seed)?;
    let signed = SignedRelease::sign_with_seed(&release, &seed);
    drop(seed);
    serde_json::to_writer_pretty(io::stdout().lock(), &signed?)?;
    println!();
    Ok(())
}

/// Reads a 32-byte pack signing seed. It is erased from memory when dropped, also after an error.
///
/// # Errors
///
/// Fails when the file is readable by other users, cannot be read, or is not exactly 32 bytes.
fn read_pack_seed(seed: &Path) -> Result<Zeroizing<[u8; 32]>> {
    use std::{fs::File, io::Read};
    let mut file = File::open(seed).context("opening the pack signing seed")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            file.metadata()?.permissions().mode() & 0o077 == 0,
            "the pack signing seed must be private to its owner"
        );
    }
    let mut seed = Zeroizing::new([0u8; 32]);
    file.read_exact(&mut seed[..])
        .context("reading a 32-byte signing seed")?;
    ensure!(
        file.read(&mut [0u8; 1])? == 0,
        "expected a 32-byte signing seed"
    );
    Ok(seed)
}

/// Creates a new random signing seed, readable only by its owner.
///
/// # Errors
///
/// Fails when the file already exists or cannot be written. Replacing a seed would lock out every
/// installer built for it.
fn create_pack_seed(path: &Path) -> Result<()> {
    use std::io::Write;

    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(directory)
        .context("creating a private temporary signing seed file")?;
    let mut seed = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut seed[..])
        .map_err(|error| anyhow::anyhow!("generating signing seed: {error}"))?;
    file.write_all(&seed[..])?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path)
        .context("saving the signing seed without replacing an existing file")?;
    Ok(())
}

/// Signing seed creation.
#[cfg(test)]
mod pack_seed_tests {
    use super::*;

    /// A new seed is private and random, and an existing one is never replaced.
    #[test]
    fn creates_a_private_seed_and_preserves_existing_seeds() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let first = directory.path().join("first.seed");
        let second = directory.path().join("second.seed");
        create_pack_seed(&first)?;
        create_pack_seed(&second)?;
        let original = read_pack_seed(&first)?;
        assert_ne!(original, read_pack_seed(&second)?);
        assert!(create_pack_seed(&first).is_err());
        assert_eq!(read_pack_seed(&first)?, original);
        Ok(())
    }
}
