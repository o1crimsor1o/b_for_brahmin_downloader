use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
};

use anyhow::{Context, Result};
use brahmin_core::{
    backend::PublicLinkBackend,
    client_state::{InstallState, InstalledApps, InstalledMods},
    manifest::{App, Manifest, Mod, Platform, Preset},
    presentation::{self, ErrorLog, Screen, SettingsForm},
    share_settings::ShareAccess,
    size::format_bytes,
};

use crate::{
    apps::{self, AppInstalled},
    cache,
    download::{self, InstallResult, KeptDownloads, Progress, Uninstalled},
};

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
        "Queue several mods",
        "Press Space (Add to queue) to queue the selected mod, or A (Queue missing and outdated) to queue every mod in the preset that isn't installed or has an update. Download queue (D) installs them one after another; the status shows which mod is downloading. A mod leaves the queue once it is installed. If one fails, the rest still download and it stays queued; see Error log. Cancel stops the queue and keeps the remaining mods queued. The queue is saved in the mods directory, so it is still there after a restart. Empty queue (E) clears it.",
    ),
    (
        "B-for-Brahmin apps",
        "Switch to Apps (Tab in the terminal) to see the B-for-Brahmin apps the publisher shares. Save selected app (Enter) downloads this platform's build, checks its SHA-256, and saves it in the apps folder shown above the list: \"B-for-Brahmin apps\" in your Downloads folder unless BRAHMIN_APPS_DIR or --apps-dir names another. Apps show Saved or Update available. Saving an update replaces the earlier build. A file of the same name that this downloader didn't save is never replaced. On Windows, close the app before saving its update.",
    ),
    (
        "Updates and uninstalling",
        "Mods this downloader installed show Installed, or Update available when the publisher changed them. Downloading an update also removes the files its new version no longer has. Uninstall selected mod (U) removes a mod's files. Installed mods the publisher no longer shares are listed above the catalog; Remove unpublished mods (X) uninstalls them. Files you changed, and files another installed mod also uses, are always kept. Mods installed by version 0.20 or earlier show as installed after you download them once more.",
    ),
    (
        "Check for catalog updates",
        "Choose Refresh catalog (R) to fetch the latest published presets and mods. The status reports whether the catalog changed. The downloader keeps the last catalog it loaded from each link and shows it at startup while it checks for updates, so you can browse it even when the share can't be reached.",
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
    confirm: Option<Confirm>,
    installed: InstalledMods,
    tab: Tab,
    queue: Vec<String>,
    apps_dir: Option<PathBuf>,
    saved_apps: InstalledApps,
    app_selected: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Mods,
    Apps,
}

enum Outcome {
    Catalog(Arc<Manifest>),
    Installed(String, InstallResult),
    Uninstalled(Uninstalled),
    Queue(QueueReport),
    AppSaved(AppInstalled),
}

/// What one run of the download queue did.
#[derive(Default)]
struct QueueReport {
    total: usize,
    installed: usize,
    failed: Vec<(String, anyhow::Error)>,
    cancelled: bool,
}

impl QueueReport {
    fn summary(&self) -> String {
        let total = self.total;
        let installed = self.installed;
        if self.cancelled {
            format!("Queue cancelled after {installed} of {total} mods · the rest stay queued")
        } else if self.failed.is_empty() {
            format!("Downloaded all {total} queued mods")
        } else {
            format!(
                "Downloaded {installed} of {total} queued mods · {} failed and stay queued, see Error log",
                self.failed.len()
            )
        }
    }
}

/// An action that waits for the user to confirm it.
enum Confirm {
    ClearKept(KeptDownloads),
    Uninstall(Vec<String>),
}

impl Browser {
    fn new(root: Option<PathBuf>, apps_dir: Option<PathBuf>) -> Self {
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
            confirm: None,
            installed: InstalledMods::default(),
            tab: Tab::Mods,
            queue: Vec::new(),
            apps_dir,
            saved_apps: InstalledApps::default(),
            app_selected: 0,
        };
        browser.reload_installed();
        browser.reload_saved_apps();
        if !browser.access.link.is_empty() {
            browser.show_saved_catalog();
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
        self.reload_installed();
        let link_changed = self.access != form.access;
        if link_changed {
            self.catalog = None;
            self.preset = 0;
            self.visible.clear();
            self.selected = 0;
            self.app_selected = 0;
        }
        self.access = form.access.clone();
        if link_changed {
            self.show_saved_catalog();
        }
        self.refresh();
        true
    }

    /// Shows the catalog saved from this link while the refresh checks for a newer one.
    fn show_saved_catalog(&mut self) {
        match cache::load(&self.access.link) {
            Ok(Some(catalog)) => {
                let stamp = catalog.last_updated.clone();
                self.update_catalog(Arc::new(catalog));
                self.status = format!("Showing the catalog saved from {stamp}");
            }
            Ok(None) => {}
            Err(error) => {
                self.errors
                    .record("Read the saved catalog", &error, &self.access);
            }
        }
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

    /// Rereads what this downloader installed into the mods directory, and its download queue.
    fn reload_installed(&mut self) {
        let root = self.root.clone().filter(|root| root.is_dir());
        let record = root
            .as_deref()
            .map_or_else(|| Ok(InstalledMods::default()), download::installed_mods);
        self.installed = record.unwrap_or_else(|error| {
            self.status = self
                .errors
                .record("Read installed mods", &error, &self.access);
            InstalledMods::default()
        });
        let queue = root
            .as_deref()
            .map_or_else(|| Ok(Vec::new()), download::queued_mods);
        self.queue = queue.unwrap_or_else(|error| {
            self.status = self
                .errors
                .record("Read the download queue", &error, &self.access);
            Vec::new()
        });
    }

    fn reload_saved_apps(&mut self) {
        let record = match self
            .apps_dir
            .as_deref()
            .filter(|directory| directory.is_dir())
        {
            Some(directory) => apps::installed_apps(directory),
            None => Ok(InstalledApps::default()),
        };
        self.saved_apps = record.unwrap_or_else(|error| {
            self.status = self.errors.record("Read saved apps", &error, &self.access);
            InstalledApps::default()
        });
    }

    fn queued(&self, entry: &Mod) -> bool {
        self.queue.contains(&entry.id)
    }

    /// Replaces the queue and saves it in the mods directory.
    fn set_queue(&mut self, queue: Vec<String>, screen: &mut Screen) -> bool {
        let Some(root) = self.existing_root("Download queue", screen) else {
            return false;
        };
        match download::save_queued_mods(&root, &queue) {
            Ok(()) => {
                self.queue = queue;
                true
            }
            Err(error) => {
                self.status = self
                    .errors
                    .record("Save the download queue", &error, &self.access);
                false
            }
        }
    }

    fn toggle_queued(&mut self, screen: &mut Screen) {
        if self.busy() {
            return;
        }
        let Some(entry) = self.selected_mod() else {
            return;
        };
        let (id, name) = (entry.id.clone(), entry.name.clone());
        let mut queue = self.queue.clone();
        let added = if let Some(index) = queue.iter().position(|queued| queued == &id) {
            queue.remove(index);
            false
        } else {
            queue.push(id);
            true
        };
        if self.set_queue(queue, screen) {
            let action = if added {
                "Queued"
            } else {
                "Removed from the queue:"
            };
            self.status = format!("{action} {name} · {}", self.queue_summary());
        }
    }

    /// Queues every mod in the active preset that isn't installed or has an update.
    fn queue_preset(&mut self, screen: &mut Screen) {
        if self.busy() {
            return;
        }
        let missing: Vec<String> = self
            .visible_mods()
            .filter(|entry| {
                self.install_state(entry) != InstallState::Installed && !self.queued(entry)
            })
            .map(|entry| entry.id.clone())
            .collect();
        if missing.is_empty() {
            self.status = "Every mod in this preset is installed, up to date, or queued".into();
            return;
        }
        let added = missing.len();
        let mut queue = self.queue.clone();
        queue.extend(missing);
        if self.set_queue(queue, screen) {
            self.status = format!("Queued {added} mods · {}", self.queue_summary());
        }
    }

    fn empty_queue(&mut self, screen: &mut Screen) {
        if self.busy() || self.queue.is_empty() {
            return;
        }
        if self.set_queue(Vec::new(), screen) {
            self.status = "Emptied the download queue".into();
        }
    }

    /// "N mods queued (size)", counting every file of each queued mod.
    fn queue_summary(&self) -> String {
        if self.queue.is_empty() {
            return "The download queue is empty".into();
        }
        let bytes: u64 = self
            .catalog
            .iter()
            .flat_map(|catalog| &catalog.mods)
            .filter(|entry| self.queued(entry))
            .flat_map(|entry| &entry.files)
            .map(|file| file.size_bytes)
            .fold(0, u64::saturating_add);
        format!(
            "{} mods queued (up to {})",
            self.queue.len(),
            format_bytes(bytes)
        )
    }

    fn download_queue(&mut self, screen: &mut Screen) {
        if self.busy() {
            return;
        }
        let Some(catalog) = self.catalog.clone() else {
            return;
        };
        if self.queue.is_empty() {
            self.status =
                "The download queue is empty. Press Space to queue the selected mod".into();
            return;
        }
        let published: Vec<String> = self
            .queue
            .iter()
            .filter(|id| catalog.mods.iter().any(|entry| &entry.id == *id))
            .cloned()
            .collect();
        if published.len() != self.queue.len() && !self.set_queue(published.clone(), screen) {
            return;
        }
        if published.is_empty() {
            self.status =
                "The queued mods are no longer published, so the queue was emptied".into();
            return;
        }
        let Some(root) = self.existing_root("Download queue", screen) else {
            return;
        };
        let access = self.access.clone();
        let progress = Arc::new(Progress::default());
        let worker_progress = Arc::clone(&progress);
        self.start(
            "Download queue",
            "Downloading the queued mods…",
            move || {
                let backend = PublicLinkBackend::new(access.password());
                let runtime = runtime()?;
                let mut report = QueueReport {
                    total: published.len(),
                    ..QueueReport::default()
                };
                for (index, id) in published.iter().enumerate() {
                    let Some(entry) = catalog.mods.iter().find(|entry| &entry.id == id) else {
                        continue;
                    };
                    worker_progress.set_step(format!(
                        "Mod {} of {}: {}",
                        index + 1,
                        report.total,
                        entry.name
                    ));
                    match runtime.block_on(download::install(
                        &backend,
                        &access.link,
                        entry,
                        &root,
                        &worker_progress,
                    )) {
                        Ok(_) => {
                            report.installed += 1;
                            let saved = download::queued_mods(&root).and_then(|mut queue| {
                                queue.retain(|queued| queued != id);
                                download::save_queued_mods(&root, &queue)
                            });
                            if let Err(error) = saved {
                                report.failed.push((
                                    format!("saving the queue after {}", entry.name),
                                    error,
                                ));
                            }
                        }
                        Err(error) if error.downcast_ref::<download::Cancelled>().is_some() => {
                            report.cancelled = true;
                            break;
                        }
                        Err(error) => report.failed.push((entry.name.clone(), error)),
                    }
                }
                Ok(Outcome::Queue(report))
            },
        );
        if self.busy() {
            self.progress = Some(progress);
        }
    }

    fn apps(&self) -> &[App] {
        self.catalog.as_deref().map_or(&[], |catalog| &catalog.apps)
    }

    fn selected_app(&self) -> Option<&App> {
        self.apps().get(self.app_selected)
    }

    fn app_label(&self, app: &App) -> String {
        let platform = Platform::current();
        let state = if app.build(platform).is_none() {
            format!("  ·  No {} build", platform.label())
        } else {
            match self.saved_apps.state(app, platform) {
                InstallState::NotInstalled => String::new(),
                InstallState::Installed => "  ·  Saved".into(),
                InstallState::UpdateAvailable => "  ·  Update available".into(),
            }
        };
        format!("{}  •  {}{state}", app.name, app.version)
    }

    fn apps_folder(&self) -> String {
        self.apps_dir.as_deref().map_or_else(
            || "Unknown. Set BRAHMIN_APPS_DIR to choose one.".into(),
            |directory| directory.display().to_string(),
        )
    }

    fn install_app(&mut self) {
        if self.busy() {
            return;
        }
        let (Some(catalog), Some(app_index)) = (
            self.catalog.clone(),
            self.selected_app().map(|_| self.app_selected),
        ) else {
            return;
        };
        let Some(directory) = self.apps_dir.clone() else {
            let error = anyhow::anyhow!(
                "The apps folder could not be determined. Set BRAHMIN_APPS_DIR or pass --apps-dir."
            );
            self.status = self.errors.record("Save app", &error, &self.access);
            return;
        };
        let access = self.access.clone();
        let progress = Arc::new(Progress::default());
        let worker_progress = Arc::clone(&progress);
        self.start(
            "Save app",
            "Downloading and verifying the app…",
            move || {
                let backend = PublicLinkBackend::new(access.password());
                let saved = runtime()?.block_on(apps::install_app(
                    &backend,
                    &access.link,
                    &catalog.apps[app_index],
                    &directory,
                    &worker_progress,
                ))?;
                Ok(Outcome::AppSaved(saved))
            },
        );
        if self.busy() {
            self.progress = Some(progress);
        }
    }

    #[cfg(feature = "tui")]
    fn switch_tab(&mut self) {
        self.tab = match self.tab {
            Tab::Mods => Tab::Apps,
            Tab::Apps => Tab::Mods,
        };
    }

    fn install_state(&self, entry: &Mod) -> InstallState {
        self.installed.state(entry)
    }

    /// The catalog line for a mod, with its install state.
    fn mod_label(&self, entry: &Mod) -> String {
        let state = match self.install_state(entry) {
            InstallState::NotInstalled => "",
            InstallState::Installed => "  ·  Installed",
            InstallState::UpdateAvailable => "  ·  Update available",
        };
        let queued = if self.queued(entry) {
            "  ·  Queued"
        } else {
            ""
        };
        format!("{}  •  {}{state}{queued}", entry.name, entry.version)
    }

    /// Mods this downloader installed that the loaded catalog no longer lists.
    fn unpublished(&self) -> Vec<String> {
        let Some(catalog) = &self.catalog else {
            return Vec::new();
        };
        self.installed
            .mods
            .keys()
            .filter(|id| catalog.mods.iter().all(|entry| &entry.id != *id))
            .cloned()
            .collect()
    }

    fn existing_root(&mut self, operation: &str, screen: &mut Screen) -> Option<PathBuf> {
        let root = self.root.clone().filter(|path| path.is_dir());
        if root.is_none() {
            let error =
                anyhow::anyhow!("Open Settings → Mods directory and choose an existing folder.");
            self.status = self.errors.record(operation, &error, &self.access);
            *screen = self.settings();
        }
        root
    }

    fn request_clear_kept(&mut self, screen: &mut Screen) {
        if self.busy() {
            return;
        }
        let Some(root) = self.existing_root("Clear kept downloads", screen) else {
            return;
        };
        match download::kept_downloads(&root) {
            Ok(kept) if kept.files == 0 => self.status = "No kept downloads to clear".into(),
            Ok(kept) => self.ask(Confirm::ClearKept(kept)),
            Err(error) => {
                self.status = self
                    .errors
                    .record("Clear kept downloads", &error, &self.access);
            }
        }
    }

    fn request_uninstall_selected(&mut self, screen: &mut Screen) {
        let Some(id) = self
            .selected_mod()
            .filter(|entry| self.install_state(entry) != InstallState::NotInstalled)
            .map(|entry| entry.id.clone())
        else {
            self.status = "The selected mod was not installed by this downloader".into();
            return;
        };
        if !self.busy() && self.existing_root("Uninstall", screen).is_some() {
            self.ask(Confirm::Uninstall(vec![id]));
        }
    }

    fn request_remove_unpublished(&mut self, screen: &mut Screen) {
        let ids = self.unpublished();
        if ids.is_empty() {
            self.status = "Every installed mod is still in the catalog".into();
            return;
        }
        if !self.busy() && self.existing_root("Uninstall", screen).is_some() {
            self.ask(Confirm::Uninstall(ids));
        }
    }

    fn ask(&mut self, confirm: Confirm) {
        self.confirm = Some(confirm);
        if let Some(question) = self.confirm_question() {
            self.status = question;
        }
    }

    /// The question for the pending confirmation.
    fn confirm_question(&self) -> Option<String> {
        Some(match self.confirm.as_ref()? {
            Confirm::ClearKept(kept) => {
                format!("Delete {kept}? Mods that use them download again.")
            }
            Confirm::Uninstall(ids) => format!(
                "Uninstall {}? Their files are deleted, except files you changed or another mod uses.",
                ids.join(", ")
            ),
        })
    }

    fn accept_confirm(&mut self) {
        let (Some(confirm), Some(root)) = (self.confirm.take(), self.root.clone()) else {
            return;
        };
        match confirm {
            Confirm::ClearKept(_) => {
                self.status = match download::clear_kept_downloads(&root) {
                    Ok(cleared) => format!("Deleted {cleared}"),
                    Err(error) => self
                        .errors
                        .record("Clear kept downloads", &error, &self.access),
                };
            }
            Confirm::Uninstall(ids) => {
                self.start("Uninstall", "Removing mod files…", move || {
                    Ok(Outcome::Uninstalled(download::uninstall(&root, &ids)?))
                });
            }
        }
    }

    fn cancel_confirm(&mut self) {
        if let Some(confirm) = self.confirm.take() {
            self.status = match confirm {
                Confirm::ClearKept(_) => "Kept downloads were not changed",
                Confirm::Uninstall(_) => "Nothing was uninstalled",
            }
            .into();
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
        let Some(root) = self.existing_root("Download", screen) else {
            return;
        };
        let id = catalog.mods[selected].id.clone();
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
                Ok(Outcome::Installed(id, result))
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
                if let Err(error) = cache::save(&self.access.link, &catalog) {
                    self.errors
                        .record("Save the catalog for offline use", &error, &self.access);
                }
                let status = self.update_catalog(catalog);
                self.with_interrupted_install_notice(status)
            }
            Ok(Outcome::Installed(id, result)) => {
                self.reload_installed();
                if self.queue.contains(&id) {
                    let queue = self
                        .queue
                        .iter()
                        .filter(|queued| **queued != id)
                        .cloned()
                        .collect();
                    let mut screen = Screen::Main;
                    self.set_queue(queue, &mut screen);
                }
                result.to_string()
            }
            Ok(Outcome::Queue(report)) => {
                self.reload_installed();
                for (name, error) in report.failed.iter() {
                    self.errors
                        .record(&format!("Download queue · {name}"), error, &self.access);
                }
                report.summary()
            }
            Ok(Outcome::AppSaved(saved)) => {
                self.reload_saved_apps();
                saved.to_string()
            }
            Ok(Outcome::Uninstalled(result)) => {
                self.reload_installed();
                result.to_string()
            }
            Err(error) if error.downcast_ref::<download::Cancelled>().is_some() => {
                error.to_string()
            }
            Err(error) => {
                if operation == "Uninstall" {
                    self.reload_installed();
                }
                if operation == "Save app" {
                    self.reload_saved_apps();
                }
                self.errors.record(operation, &error, &self.access)
            }
        };
    }

    fn about_details(&self) -> [(&str, String); 5] {
        let catalog = self.catalog.as_deref();
        [
            (
                "Mods directory",
                self.root
                    .as_deref()
                    .map_or_else(|| "Not set".into(), |root| root.display().to_string()),
            ),
            ("Apps folder", self.apps_folder()),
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
            (
                "Available apps",
                catalog.map_or(0, |catalog| catalog.apps.len()).to_string(),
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
        let app_id = self.selected_app().map(|app| app.id.clone());
        self.app_selected = app_id
            .and_then(|id| catalog.apps.iter().position(|app| app.id == id))
            .unwrap_or(0);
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
            confirm: None,
            installed: InstalledMods::default(),
            tab: Tab::Mods,
            queue: Vec::new(),
            apps_dir: None,
            saved_apps: InstalledApps::default(),
            app_selected: 0,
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
