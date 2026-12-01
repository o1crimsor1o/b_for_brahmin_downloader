use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
};

use anyhow::{Context, Result};
use brahmin_core::{
    backend::PublicLinkBackend,
    manifest::Manifest,
    presentation::{self, ErrorLog, Screen, SettingsForm},
    share_settings::ShareAccess,
};

use crate::download::{self, InstallResult};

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
        "Download a mod",
        "Select a mod, check the prerequisites shown below the catalog controls, and choose Download selected mod (Enter). The downloader verifies the bundle before installation and keeps existing files marked for preservation.",
    ),
    (
        "If the catalog or download fails",
        "Recent errors appear below the catalog as they happen. Open Error log (L) for more room. If the catalog cannot load, confirm the link and optional password with the publisher. Retry with Load catalog (R).",
    ),
];

pub struct Browser {
    access: ShareAccess,
    root: Option<PathBuf>,
    errors: ErrorLog,
    catalog: Option<Arc<Manifest>>,
    selected: usize,
    status: String,
    pending: Option<(&'static str, mpsc::Receiver<Result<Outcome>>)>,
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
            selected: 0,
            status: "Open Settings to add a Proton Drive Viewer link.".into(),
            pending: None,
        };
        if !browser.access.link.is_empty() {
            browser.load();
        }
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
        self.access = form.access.clone();
        self.load();
        true
    }

    fn busy(&self) -> bool {
        self.pending.is_some()
    }

    fn load(&mut self) -> bool {
        if self.busy() {
            return true;
        }
        if let Err(error) = self.access.validate(presentation::SETTINGS_LOCATION) {
            self.status = self.errors.record("Load catalog", &error, &self.access);
            return false;
        }
        self.catalog = None;
        self.selected = 0;
        let access = self.access.clone();
        self.start("Load catalog", "Loading catalog…", move || {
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
        if self.selected >= catalog.mods.len() {
            return;
        }
        let Some(root) = self.root.clone().filter(|path| path.is_dir()) else {
            let error =
                anyhow::anyhow!("Open Settings → Mods directory and choose an existing folder.");
            self.status = self.errors.record("Download", &error, &self.access);
            *screen = self.settings();
            return;
        };
        let access = self.access.clone();
        let selected = self.selected;
        self.start(
            "Download",
            "Downloading and verifying bundle…",
            move || {
                let backend = PublicLinkBackend::new(access.password());
                let result = runtime()?.block_on(download::install(
                    &backend,
                    &access.link,
                    &catalog.mods[selected],
                    &root,
                ))?;
                Ok(Outcome::Installed(result))
            },
        );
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
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("the downloader worker exited unexpectedly"))
            }
        };
        self.pending = None;
        self.status = match outcome {
            Ok(Outcome::Catalog(catalog)) => {
                let count = catalog.mods.len();
                self.catalog = Some(catalog);
                format!("{count} mods available")
            }
            Ok(Outcome::Installed(result)) => {
                format!(
                    "Installed {} files, preserved {} existing files",
                    result.installed, result.preserved
                )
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

    fn selected_mod(&self) -> Option<&brahmin_core::manifest::Mod> {
        self.catalog.as_ref()?.mods.get(self.selected)
    }
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("starting the downloader runtime")
}
