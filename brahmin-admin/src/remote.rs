//! The remote file inventory screen.
//!
//! Compares the files in the public share with the published manifest and can move files to Trash.
//! A file is always trashed by the ID it had when it was listed, so a file that was replaced in the
//! meantime is not touched.

use std::collections::BTreeMap;

use anyhow::Result;
use brahmin_core::{
    backend::{ProtonBackend, PublicLinkBackend},
    manifest::{MANIFEST_FILENAME, ManifestFile},
    share_settings::ShareAccess,
};

use crate::publish::read_public_manifest;

/// The share's files matched with the published manifest.
pub struct Inventory {
    /// File count, manifest timestamp, and presets.
    pub summary: String,
    /// One row per file, sorted by path. Includes files that are listed but missing.
    pub rows: Vec<Row>,
    /// Why the published manifest could not be read, if it exists but is unreadable.
    pub manifest_error: Option<anyhow::Error>,
}

/// One file in the inventory.
pub struct Row {
    /// Path in the share, with the share's secrets removed.
    pub path: String,
    /// Where the file was found and what the manifest says about it.
    pub detail: String,
    /// How to trash the file. `None` when it is not in the share.
    pub target: Option<TrashTarget>,
    /// A mod or app file the published catalog no longer references.
    pub unreferenced: bool,
}

/// A file that can be moved to Trash.
#[derive(Clone)]
pub struct TrashTarget {
    /// Path in the share.
    path: String,
    /// Proton Drive ID the file had when it was listed.
    uid: String,
    /// Path for display, with the share's secrets removed.
    pub label: String,
    /// What removing the file would break.
    pub impact: &'static str,
}

impl TrashTarget {
    /// Moves this file to Trash.
    ///
    /// # Errors
    ///
    /// Fails for the same reasons as [`trash_all`].
    pub async fn trash(self, root: &str, access: &ShareAccess) -> Result<()> {
        trash_all(&[self], root, access).await
    }
}

/// Moves files to Proton Drive Trash. `root` is the authenticated path of the share.
///
/// # Errors
///
/// Fails when the path is invalid, the share cannot be verified, or a file changed since it was
/// listed.
pub async fn trash_all(targets: &[TrashTarget], root: &str, access: &ShareAccess) -> Result<()> {
    crate::drive_path(root)?;
    let files: Vec<_> = targets
        .iter()
        .map(|target| (target.path.as_str(), target.uid.as_str()))
        .collect();
    crate::drive::CliBackend::new(access.password())
        .trash_public_files(root, &access.link, &files)
        .await
}

/// Lists the share and matches it with the published manifest.
///
/// # Errors
///
/// Fails when the share cannot be listed. An unreadable manifest is reported in the result.
pub async fn inspect(access: &ShareAccess) -> Result<Inventory> {
    let backend = PublicLinkBackend::new(access.password());
    inspect_backend(&backend, access).await
}

/// Builds the inventory with any backend.
///
/// # Errors
///
/// Fails when the share cannot be listed.
pub(crate) async fn inspect_backend(
    backend: &impl ProtonBackend,
    access: &ShareAccess,
) -> Result<Inventory> {
    let paths: BTreeMap<_, _> = backend
        .list_shared_folder(&access.link)
        .await?
        .into_iter()
        .map(|entry| (entry.path, entry.uid))
        .collect();
    let mut configured = BTreeMap::new();
    let mut manifest_error = None;
    let summary = if paths.contains_key(MANIFEST_FILENAME) {
        match read_public_manifest(backend, &access.link).await {
            Ok((manifest, _)) => {
                for entry in &manifest.mods {
                    let presets = manifest
                        .presets
                        .iter()
                        .filter(|preset| match &preset.mod_ids {
                            Some(ids) => ids.contains(&entry.id),
                            None => match preset.id.as_str() {
                                "all" => true,
                                "no_nsfw" => !entry.nsfw,
                                id => entry.presets.iter().any(|tag| tag == id),
                            },
                        })
                        .map(|preset| preset.label.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    let info = format!(
                        "Mod {} ({}) · version {}\nNexus Mods {}\nPresets {}",
                        entry.name,
                        entry.id,
                        entry.version,
                        entry.nexus_url.as_deref().unwrap_or("—"),
                        if presets.is_empty() { "—" } else { &presets }
                    );
                    for file in &entry.files {
                        configured.insert(file.path.clone(), file_detail(&info, file));
                    }
                }
                for app in &manifest.apps {
                    let info = format!(
                        "App {} ({}) · version {}\nURL {}",
                        app.name,
                        app.id,
                        app.version,
                        app.url.as_deref().unwrap_or("—")
                    );
                    for file in &app.files {
                        configured.insert(
                            file.file.path.clone(),
                            file_detail(
                                &format!("{info}\nPlatform {:?}", file.platform),
                                &file.file,
                            ),
                        );
                    }
                }
                let labels = manifest
                    .presets
                    .iter()
                    .map(|preset| preset.label.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(
                    "{} remote files · Catalog {}\nPresets {}",
                    paths.len(),
                    manifest.last_updated,
                    if labels.is_empty() { "—" } else { &labels }
                )
            }
            Err(error) => {
                manifest_error = Some(error);
                format!(
                    "{} remote files · Published catalog could not be read",
                    paths.len()
                )
            }
        }
    } else {
        format!("{} remote files · No published catalog", paths.len())
    };
    let has_catalog = paths.contains_key(MANIFEST_FILENAME) && manifest_error.is_none();
    let mut rows = BTreeMap::new();
    for (path, uid) in paths {
        let unreferenced = has_catalog
            && (path.starts_with("mods/") || path.starts_with("apps/"))
            && !configured.contains_key(&path);
        let (detail, impact) = if path == MANIFEST_FILENAME {
            (
                "Published catalog JSON".into(),
                "Downloaders will be unable to load or refresh the catalog.",
            )
        } else if let Some(metadata) = configured.remove(&path) {
            (
                format!("On Drive and in catalog\n{metadata}"),
                "The published catalog will still reference this file. Downloads that need it will fail.",
            )
        } else if has_catalog {
            (
                "On Drive · No catalog entry".into(),
                "The file will disappear from the public share.",
            )
        } else {
            (
                "On Drive · Catalog metadata unavailable".into(),
                "The file will disappear from the share. Its catalog references could not be checked.",
            )
        };
        let label = access.redact(&path);
        let target = TrashTarget {
            path: path.clone(),
            uid,
            label: label.clone(),
            impact,
        };
        rows.insert(
            path,
            Row {
                path: label,
                detail: access.redact(&detail),
                target: Some(target),
                unreferenced,
            },
        );
    }
    for (path, detail) in configured {
        rows.insert(
            path.clone(),
            Row {
                path: access.redact(&path),
                detail: format!(
                    "Missing from Drive · Listed in catalog\n{}",
                    access.redact(&detail)
                ),
                target: None,
                unreferenced: false,
            },
        );
    }
    Ok(Inventory {
        summary: access.redact(&summary),
        rows: rows.into_values().collect(),
        manifest_error,
    })
}

impl Inventory {
    /// Returns the mod and app files that the published manifest does not use.
    pub fn unreferenced(&self) -> Vec<TrashTarget> {
        self.rows
            .iter()
            .filter(|row| row.unreferenced)
            .filter_map(|row| row.target.clone())
            .collect()
    }
}

/// Adds a file's size, hash, and update policy to its owner's details.
fn file_detail(info: &str, file: &ManifestFile) -> String {
    format!(
        "{info}\nExpected size {} bytes\nExpected SHA-256 {}\nUpdate policy {:?}",
        file.size_bytes, file.sha256, file.update_policy
    )
}

impl Inventory {
    /// Draws the inventory and returns the file whose trash button was clicked. The buttons are
    /// disabled when `enabled` is false.
    #[cfg(feature = "gui")]
    pub fn gui(&self, ui: &mut eframe::egui::Ui, enabled: bool) -> Option<TrashTarget> {
        use eframe::egui;
        let mut selected = None;
        brahmin_core::presentation::gui_heading(ui, "Public Drive files and catalog");
        ui.label(&self.summary);
        egui::ScrollArea::vertical()
            .id_salt("remote_files")
            .show(ui, |ui| {
                for (index, row) in self.rows.iter().enumerate() {
                    ui.push_id(index, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new(&row.path).strong());
                            if let Some(target) = &row.target
                                && ui
                                    .add_enabled(enabled, egui::Button::new("Move to Trash…"))
                                    .clicked()
                            {
                                selected = Some(target.clone());
                            }
                        });
                        ui.add(egui::Label::new(&row.detail).selectable(true));
                        ui.separator();
                    });
                }
            });
        selected
    }
}
