use std::collections::BTreeMap;

use anyhow::Result;
use brahmin_core::{
    backend::{ProtonBackend, PublicLinkBackend},
    manifest::{MANIFEST_FILENAME, ManifestFile},
    share_settings::ShareAccess,
};

use crate::publish::read_public_manifest;

pub struct Inventory {
    pub summary: String,
    pub rows: Vec<Row>,
    pub manifest_error: Option<anyhow::Error>,
}

pub struct Row {
    pub path: String,
    pub detail: String,
    pub target: Option<TrashTarget>,
    /// A mod or app file the published catalog no longer references.
    pub unreferenced: bool,
}

#[derive(Clone)]
pub struct TrashTarget {
    path: String,
    uid: String,
    pub label: String,
    pub impact: &'static str,
}

impl TrashTarget {
    pub async fn trash(self, root: &str, access: &ShareAccess) -> Result<()> {
        trash_all(&[self], root, access).await
    }
}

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

pub async fn inspect(access: &ShareAccess) -> Result<Inventory> {
    let backend = PublicLinkBackend::new(access.password());
    inspect_backend(&backend, access).await
}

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
    pub fn unreferenced(&self) -> Vec<TrashTarget> {
        self.rows
            .iter()
            .filter(|row| row.unreferenced)
            .filter_map(|row| row.target.clone())
            .collect()
    }
}

fn file_detail(info: &str, file: &ManifestFile) -> String {
    format!(
        "{info}\nExpected size {} bytes\nExpected SHA-256 {}\nUpdate policy {:?}",
        file.size_bytes, file.sha256, file.update_policy
    )
}

impl Inventory {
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

    #[cfg(feature = "tui")]
    pub fn tui(
        &self,
        frame: &mut ratatui::Frame<'_>,
        area: ratatui::layout::Rect,
        selection: &mut ratatui::widgets::ListState,
    ) {
        use brahmin_core::presentation::terminal_text;
        use ratatui::{
            layout::{Constraint, Layout},
            widgets::{List, Paragraph, Wrap},
        };
        let [summary, body] =
            Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(area);
        frame.render_widget(
            Paragraph::new(
                self.summary
                    .lines()
                    .map(terminal_text)
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            summary,
        );
        let [files, details] =
            Layout::horizontal([Constraint::Percentage(48), Constraint::Percentage(52)])
                .areas(body);
        let items = self.rows.iter().map(|row| {
            let path = terminal_text(&row.path);
            if row.target.is_some() {
                path
            } else {
                format!("[Missing] {path}")
            }
        });
        frame.render_stateful_widget(
            List::new(items)
                .block(brahmin_core::presentation::tui_box().title("Public Drive paths"))
                .highlight_style(brahmin_core::presentation::tui_selected()),
            files,
            selection,
        );
        let detail = selection
            .selected()
            .and_then(|index| self.rows.get(index))
            .map_or("Choose a file to see its details.", |row| {
                row.detail.as_str()
            });
        let text = detail
            .lines()
            .map(terminal_text)
            .collect::<Vec<_>>()
            .join("\n");
        frame.render_widget(
            Paragraph::new(text)
                .block(brahmin_core::presentation::tui_box().title("Catalog details"))
                .wrap(Wrap { trim: false }),
            details,
        );
    }
}
