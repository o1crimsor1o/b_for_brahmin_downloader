use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use brahmin_core::{
    backend::{ProtonBackend, PublicLinkBackend},
    manifest::{MANIFEST_FILENAME, ManifestFile},
    share_settings::ShareAccess,
};

use crate::publish::read_public_manifest;

pub struct Inventory {
    pub summary: String,
    pub rows: Vec<(String, String)>,
    pub manifest_error: Option<anyhow::Error>,
}

pub async fn inspect(access: &ShareAccess) -> Result<Inventory> {
    let backend = PublicLinkBackend::new(access.password());
    inspect_backend(&backend, access).await
}

pub(crate) async fn inspect_backend(
    backend: &impl ProtonBackend,
    access: &ShareAccess,
) -> Result<Inventory> {
    let paths: BTreeSet<_> = backend
        .list_shared_folder(&access.link)
        .await?
        .into_iter()
        .map(|entry| entry.path)
        .collect();
    let mut configured = BTreeMap::new();
    let mut manifest_error = None;
    let summary = if paths.contains(MANIFEST_FILENAME) {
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
    let has_catalog = paths.contains(MANIFEST_FILENAME) && manifest_error.is_none();
    let mut rows = BTreeMap::new();
    for path in paths {
        let detail = if path == MANIFEST_FILENAME {
            "Published catalog JSON".to_owned()
        } else if let Some(metadata) = configured.remove(&path) {
            format!("On Drive and in catalog\n{metadata}")
        } else if has_catalog {
            "On Drive · No catalog entry".to_owned()
        } else {
            "On Drive · Catalog metadata unavailable".to_owned()
        };
        rows.insert(path, detail);
    }
    rows.extend(configured.into_iter().map(|(path, detail)| {
        (
            path,
            format!("Missing from Drive · Listed in catalog\n{detail}"),
        )
    }));
    Ok(Inventory {
        summary: access.redact(&summary),
        rows: rows
            .into_iter()
            .map(|(path, detail)| (access.redact(&path), access.redact(&detail)))
            .collect(),
        manifest_error,
    })
}

fn file_detail(info: &str, file: &ManifestFile) -> String {
    format!(
        "{info}\nExpected size {} bytes\nExpected SHA-256 {}\nUpdate policy {:?}",
        file.size_bytes, file.sha256, file.update_policy
    )
}

impl Inventory {
    #[cfg(feature = "gui")]
    pub fn gui(&self, ui: &mut eframe::egui::Ui) {
        use eframe::egui;
        ui.heading("Public Drive files and catalog");
        ui.label(&self.summary);
        egui::ScrollArea::vertical()
            .id_salt("remote_files")
            .show(ui, |ui| {
                for (path, detail) in &self.rows {
                    ui.label(egui::RichText::new(path).strong());
                    ui.add(egui::Label::new(detail).selectable(true));
                    ui.separator();
                }
            });
    }

    #[cfg(feature = "tui")]
    pub fn tui(
        &self,
        frame: &mut ratatui::Frame<'_>,
        area: ratatui::layout::Rect,
        scroll: &mut u16,
    ) {
        use brahmin_core::presentation::terminal_text;
        use ratatui::widgets::{Block, Paragraph, Wrap};

        let block = Block::bordered().title("Public Drive files and catalog");
        let inner = block.inner(area);
        let text = self
            .summary
            .lines()
            .map(terminal_text)
            .chain(self.rows.iter().flat_map(|(path, detail)| {
                std::iter::once(String::new())
                    .chain(std::iter::once(terminal_text(path)))
                    .chain(detail.lines().map(terminal_text))
            }))
            .collect::<Vec<_>>()
            .join("\n");
        let width = usize::from(inner.width).max(1);
        let lines: usize = text
            .lines()
            .map(|line| line.chars().count().div_ceil((width / 2).max(1)).max(1))
            .sum();
        *scroll = (*scroll).min(
            u16::try_from(lines.saturating_sub(usize::from(inner.height))).unwrap_or(u16::MAX),
        );
        frame.render_widget(
            Paragraph::new(text)
                .block(block)
                .wrap(Wrap { trim: false })
                .scroll((*scroll, 0)),
            area,
        );
    }
}
