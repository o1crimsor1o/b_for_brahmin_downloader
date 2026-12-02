use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
};

use anyhow::{Context, Result};
use brahmin_core::{
    backend::PublicLinkBackend,
    manifest::{Manifest, Mod, Preset},
    presentation::{self, ErrorLog, Screen, SettingsForm},
    share_settings::ShareAccess,
};

use crate::download::{self, InstallResult, KeptDownloads, Progress};

#[cfg(feature = "gui")]
mod gui;
#[cfg(feature = "gui")]
pub use gui::run as gui;
#[cfg(feature = "tui")]
mod tui;
#[cfg(feature = "tui")]
pub use tui::run as tui;

const HELP: &[(&str, &str)] = &[
    (
        "Get the Viewer link",
        "Ask the publisher for the full Proton Drive folder link, including the part after #. You can use it without a Proton account.",
    ),
    (
        "Connect in Settings (S in the terminal)",
        "Paste the link into Proton Drive Viewer link. Fill in Share password only if the publisher sent a separate password. Choose Apply (Enter) to load the list of mods. Settings stay in this session.",
    ),
    (
        "Choose where downloads go",
        "Use the detected B-for-Brahmin library or choose an existing folder under Mods directory in Settings. You can leave it blank to browse the catalog.",
    ),
    (
        "Browse presets and download a mod",
        "Choose a publisher preset above the catalog (Left or Right in the terminal). Move through its mods with Up or Down, check the listed prerequisites, and choose Download selected mod (Enter). The downloader verifies the selected mod files before installation and keeps existing files marked for preservation.",
    ),
    (
        "Check for catalog updates",
        "Choose Refresh catalog (R) to fetch the latest published presets and mods. The status reports whether the catalog changed. If the check fails, you can still browse the last loaded catalog.",
    ),
    (
        "Pause, cancel, and free space",
        "Choose Cancel download (C) to stop. Files that finished downloading and verifying are kept and reused by the next download. Choose Clear kept downloads (K) to delete them and free disk space. Clearing is refused while an interrupted install still needs them.",
    ),
    (
        "If the catalog or download fails",
        "Recent errors appear below the catalog as they happen. Open Error log (L) for more room. If the catalog cannot load, confirm the link and optional password with the publisher.",
    ),
];

pub struct Browser {
    access: ShareAccess,
    root: Option<PathBuf>,
    errors: ErrorLog,
    catalog: Option<Arc<Manifest>>,
    preset: usize,
    visible: Vec<usize>,
    selected: usize,
    status: String,
    pending: Option<(&'static str, mpsc::Receiver<Result<Outcome>>)>,
    progress: Option<Arc<Progress>>,
    clear_confirm: Option<KeptDownloads>,
}

enum Outcome {
    Catalog(Arc<Manifest>),
    Installed(InstallResult),
}

impl Browser {
    fn new(root: Option<PathBuf>) -> Self {
        let mut browser = Self {
            access: ShareAccess::from_env(),
            root,
            errors: ErrorLog::default(),
            catalog: None,
            preset: 0,
            visible: Vec::new(),
            selected: 0,
            status: "Open Settings to add a Proton Drive Viewer link.".into(),
            pending: None,
            progress: None,
            clear_confirm: None,
        };
        if !browser.access.link.is_empty() {
            browser.refresh();
        }
        browser.status = browser.with_interrupted_install_notice(browser.status.clone());
        browser
    }

    fn settings(&self) -> Screen {
        Screen::Settings(SettingsForm::new(
            self.access.clone(),
            self.root
                .as_deref()
                .map_or_else(String::new, |path| path.display().to_string()),
            "Mods directory",
            "Choose an existing B-for-Brahmin mod library or another download directory. You can leave it blank to browse the catalog.",
        ))
    }

    fn apply_settings(&mut self, form: &mut SettingsForm) -> bool {
        let result = form.validate().and_then(|()| {
            let directory = form.directory.trim();
            if self
                .root
                .as_deref()
                .is_some_and(|path| path.to_string_lossy() == directory)
            {
                return Ok(self.root.clone());
            }
            let root = (!directory.is_empty()).then(|| PathBuf::from(directory));
            anyhow::ensure!(
                root.as_deref().is_none_or(std::path::Path::is_dir),
                "Choose an existing folder in Mods directory."
            );
            Ok(root)
        });
        let root = match result {
            Ok(root) => root,
            Err(error) => {
                self.status = self.errors.record("Apply settings", &error, &form.access);
                return false;
            }
        };
        self.root = root;
        if self.access != form.access {
            self.catalog = None;
            self.preset = 0;
            self.visible.clear();
            self.selected = 0;
        }
        self.access = form.access.clone();
        self.refresh();
        true
    }

    fn with_interrupted_install_notice(&mut self, status: String) -> String {
        let Some(root) = &self.root else {
            return status;
        };
        match download::interrupted_install(root) {
            Ok(Some(mods)) => {
                format!(
                    "{status} · An interrupted install of {mods} finishes before the next download"
                )
            }
            Ok(None) => status,
            Err(error) => self
                .errors
                .record("Check interrupted installs", &error, &self.access),
        }
    }

    fn request_clear_kept(&mut self, screen: &mut Screen) {
        if self.busy() {
            return;
        }
        let Some(root) = self.root.clone().filter(|path| path.is_dir()) else {
            let error =
                anyhow::anyhow!("Open Settings → Mods directory and choose an existing folder.");
            self.status = self
                .errors
                .record("Clear kept downloads", &error, &self.access);
            *screen = self.settings();
            return;
        };
        match download::kept_downloads(&root) {
            Ok(kept) if kept.files == 0 => self.status = "No kept downloads to clear".into(),
            Ok(kept) => {
                self.status = format!("Delete {kept}? Mods that use them download again.");
                self.clear_confirm = Some(kept);
            }
            Err(error) => {
                self.status = self
                    .errors
                    .record("Clear kept downloads", &error, &self.access);
            }
        }
    }

    fn confirm_clear_kept(&mut self) {
        if self.clear_confirm.take().is_none() {
            return;
        }
        let Some(root) = &self.root else {
            return;
        };
        self.status = match download::clear_kept_downloads(root) {
            Ok(cleared) => format!("Deleted {cleared}"),
            Err(error) => self
                .errors
                .record("Clear kept downloads", &error, &self.access),
        };
    }

    fn cancel_clear_kept(&mut self) {
        if self.clear_confirm.take().is_some() {
            self.status = "Kept downloads were not changed".into();
        }
    }

    fn downloading(&self) -> bool {
        self.progress.is_some()
    }

    fn cancel_download(&mut self) {
        if let Some(progress) = &self.progress {
            progress.cancel();
            self.status = progress.summary();
        }
    }

    fn busy(&self) -> bool {
        self.pending.is_some()
    }

    fn refresh(&mut self) -> bool {
        if self.busy() {
            return true;
        }
        if let Err(error) = self.access.validate(presentation::SETTINGS_LOCATION) {
            self.status = self.errors.record("Refresh catalog", &error, &self.access);
            return false;
        }
        let access = self.access.clone();
        self.start("Refresh catalog", "Checking for catalog updates…", move || {
            let backend = PublicLinkBackend::new(access.password());
            let catalog = runtime()?.block_on(download::load_manifest(&backend, &access.link))
                .context("Check the Viewer link and optional password in Settings, then retry. See Error log for details")?;
            Ok(Outcome::Catalog(Arc::new(catalog)))
        });
        true
    }

    fn install(&mut self, screen: &mut Screen) {
        if self.busy() {
            return;
        }
        let Some(catalog) = self.catalog.clone() else {
            return;
        };
        let Some(&selected) = self.visible.get(self.selected) else {
            return;
        };
        let Some(root) = self.root.clone().filter(|path| path.is_dir()) else {
            let error =
                anyhow::anyhow!("Open Settings → Mods directory and choose an existing folder.");
            self.status = self.errors.record("Download", &error, &self.access);
            *screen = self.settings();
            return;
        };
        let access = self.access.clone();
        let progress = Arc::new(Progress::default());
        let worker_progress = Arc::clone(&progress);
        self.start(
            "Download",
            "Downloading and verifying mod files…",
            move || {
                let backend = PublicLinkBackend::new(access.password());
                let result = runtime()?.block_on(download::install(
                    &backend,
                    &access.link,
                    &catalog.mods[selected],
                    &root,
                    &worker_progress,
                ))?;
                Ok(Outcome::Installed(result))
            },
        );
        if self.busy() {
            self.progress = Some(progress);
        }
    }

    fn start(
        &mut self,
        operation: &'static str,
        status: &str,
        work: impl FnOnce() -> Result<Outcome> + Send + 'static,
    ) {
        let (sender, receiver) = mpsc::channel();
        match thread::Builder::new()
            .name("brahmin-download".into())
            .spawn(move || {
                let _ = sender.send(work());
            }) {
            Ok(_) => {
                self.status = status.to_owned();
                self.pending = Some((operation, receiver));
            }
            Err(error) => self.status = self.errors.record(operation, &error.into(), &self.access),
        }
    }

    fn poll(&mut self) {
        let Some((operation, pending)) = &self.pending else {
            return;
        };
        let operation = *operation;
        let outcome = match pending.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                if let Some(progress) = &self.progress {
                    self.status = progress.summary();
                }
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("the downloader worker exited unexpectedly"))
            }
        };
        self.pending = None;
        self.progress = None;
        self.status = match outcome {
            Ok(Outcome::Catalog(catalog)) => {
                let status = self.update_catalog(catalog);
                self.with_interrupted_install_notice(status)
            }
            Ok(Outcome::Installed(result)) => result.to_string(),
            Err(error) if error.downcast_ref::<download::Cancelled>().is_some() => {
                error.to_string()
            }
            Err(error) => self.errors.record(operation, &error, &self.access),
        };
    }

    fn about_details(&self) -> [(&str, String); 3] {
        let catalog = self.catalog.as_deref();
        [
            (
                "Mods directory",
                self.root
                    .as_deref()
                    .map_or_else(|| "Not set".into(), |root| root.display().to_string()),
            ),
            (
                "Catalog timestamp",
                catalog.map_or_else(
                    || "No catalog loaded".into(),
                    |catalog| catalog.last_updated.clone(),
                ),
            ),
            (
                "Available mods",
                catalog.map_or(0, |catalog| catalog.mods.len()).to_string(),
            ),
        ]
    }

    fn update_catalog(&mut self, catalog: Arc<Manifest>) -> String {
        if self.catalog.as_deref() == Some(catalog.as_ref()) {
            return "Catalog is up to date".into();
        }
        let had_catalog = self.catalog.is_some();
        let preset_id = self.active_preset().map(|preset| preset.id.clone());
        let mod_id = self.selected_mod().map(|entry| entry.id.clone());
        let count = catalog.mods.len();
        let preset = preset_id
            .and_then(|id| catalog.presets.iter().position(|preset| preset.id == id))
            .unwrap_or(0);
        self.catalog = Some(catalog);
        self.select_preset(preset);
        let selection = mod_id.and_then(|id| self.visible_mods().position(|entry| entry.id == id));
        if let Some(index) = selection {
            self.selected = index;
        }
        if had_catalog {
            format!("Catalog updated · {count} mods available")
        } else {
            format!("Catalog loaded · {count} mods available")
        }
    }

    fn active_preset(&self) -> Option<&Preset> {
        self.catalog.as_ref()?.presets.get(self.preset)
    }

    fn select_preset(&mut self, index: usize) {
        let Some(catalog) = &self.catalog else {
            return;
        };
        self.preset = index.min(catalog.presets.len().saturating_sub(1));
        self.selected = 0;
        let preset = catalog.presets.get(self.preset);
        self.visible = if let Some(ids) = preset.and_then(|preset| preset.mod_ids.as_ref()) {
            let by_id: HashMap<_, _> = catalog
                .mods
                .iter()
                .enumerate()
                .map(|(index, entry)| (entry.id.as_str(), index))
                .collect();
            ids.iter()
                .filter_map(|id| by_id.get(id.as_str()).copied())
                .collect()
        } else {
            catalog
                .mods
                .iter()
                .enumerate()
                .filter_map(|(index, entry)| {
                    let included = match preset.map(|preset| preset.id.as_str()) {
                        None | Some("all") => true,
                        Some("no_nsfw") => !entry.nsfw,
                        Some(id) => entry.presets.iter().any(|tag| tag == id),
                    };
                    included.then_some(index)
                })
                .collect()
        };
    }

    fn visible_mods(&self) -> impl Iterator<Item = &Mod> {
        self.catalog
            .iter()
            .flat_map(|catalog| self.visible.iter().map(|&index| &catalog.mods[index]))
    }

    fn selected_mod(&self) -> Option<&Mod> {
        let &index = self.visible.get(self.selected)?;
        self.catalog.as_ref()?.mods.get(index)
    }
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("starting the downloader runtime")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_keeps_selection_by_id_when_preset_order_and_label_change() -> Result<()> {
        let mut browser = Browser {
            access: ShareAccess::default(),
            root: None,
            errors: ErrorLog::default(),
            catalog: None,
            preset: 0,
            visible: Vec::new(),
            selected: 0,
            status: String::new(),
            pending: None,
            progress: None,
            clear_confirm: None,
        };
        let mut catalog: Manifest = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "last_updated": "2026-12-01T00:00:00Z",
            "apps": [],
            "presets": [
                {"id": "all", "label": "All"},
                {"id": "rotation", "label": "Rotation", "mod_ids": ["second", "first"]}
            ],
            "mods": [
                {"id": "first", "name": "First", "version": "1", "nsfw": false, "files": []},
                {"id": "second", "name": "Second", "version": "1", "nsfw": false, "files": []}
            ]
        }))?;
        browser.update_catalog(Arc::new(catalog.clone()));
        browser.select_preset(1);
        assert_eq!(browser.selected_mod().unwrap().id, "second");

        catalog.presets.swap(0, 1);
        catalog.presets[0].label = "Current Rotation".into();
        catalog.presets[0].mod_ids = Some(vec!["first".into(), "second".into()]);
        let catalog = Arc::new(catalog);
        assert_eq!(
            browser.update_catalog(catalog.clone()),
            "Catalog updated · 2 mods available"
        );
        assert_eq!(browser.active_preset().unwrap().label, "Current Rotation");
        assert_eq!(browser.selected, 1);
        assert_eq!(browser.selected_mod().unwrap().id, "second");
        assert_eq!(browser.update_catalog(catalog), "Catalog is up to date");
        Ok(())
    }
}
