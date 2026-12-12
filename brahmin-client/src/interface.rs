//! The mod catalog window.
//!
//! [`Browser`] holds the state and does not depend on egui. The `gui` submodule draws it. Downloads
//! run on one worker thread at a time: [`Browser::start`] begins a task, and [`Browser::poll`]
//! collects the result at the start of each frame.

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

/// Help topics as title and text. Keep the button names in step with the window.
const HELP: &[(&str, &str)] = &[
    (
        "Did someone send you a pack?",
        "If you received brahmin-pack-installer.exe, open that file and choose Help with this pack. This Downloader window lets you pick individual mods from a shared list.",
    ),
    (
        "Open a shared list",
        "Downloader opens the default catalog automatically. To browse another share, open Settings, paste its full Proton Drive Viewer link including the part after #, and choose Apply. Enter a password only if the publisher gave you one separately.",
    ),
    (
        "Choose where mods are saved",
        "Use the B for Brahmin library the app found, or choose an existing folder under Mods directory in Settings. You can leave it blank if you only want to look.",
    ),
    (
        "Find and download a mod",
        "Choose a preset, which is a list the publisher put together. Pick a mod, check what it needs to work, then choose Install or update selected mod. The Downloader checks the files before saving them.",
    ),
    (
        "Download several mods",
        "Use Add to queue to pick one mod, or Queue missing and outdated for the whole preset. Choose Download queue to start. A failed mod stays in the queue and the next one starts. The queue is remembered after you close the app. Empty queue clears it.",
    ),
    (
        "Save another Brahmin app",
        "Open Apps, pick an app and choose Download selected app. The app is saved in the folder shown above the list. On Windows, close that app before saving its update.",
    ),
    (
        "Update or remove a mod",
        "Refresh catalog checks for changes. Download a mod marked Update available to replace the old version. Uninstall selected mod removes a mod. Remove unpublished mods removes mods that the publisher took off the list. Files you edited and files another installed mod still needs are kept.",
    ),
    (
        "Cancel or free up space",
        "Cancel download stops the current download or queue. Files that finished and passed the check can be reused next time. Clear kept downloads frees space when those files are no longer needed to finish an interrupted install.",
    ),
    (
        "If something goes wrong",
        "Open Error log to see what failed. If the list won't load, check the link and any separate password. The Downloader can show the last list it loaded if Proton Drive is temporarily unavailable.",
    ),
];

/// State of the catalog window.
pub struct Browser {
    /// Viewer link and password for this session.
    access: ShareAccess,
    /// Mods folder, when one is set. It may not exist.
    root: Option<PathBuf>,
    /// Errors recorded this session.
    errors: ErrorLog,
    /// The loaded catalog, saved or fresh.
    catalog: Option<Arc<Manifest>>,
    /// Index of the active preset.
    preset: usize,
    /// Catalog indices of the mods in the active preset, in order.
    visible: Vec<usize>,
    /// Position of the selected mod in `visible`.
    selected: usize,
    /// Text in the status bar.
    status: String,
    /// Name and result channel of the running task.
    pending: Option<(&'static str, mpsc::Receiver<Result<Outcome>>)>,
    /// Progress of the running download.
    progress: Option<Arc<Progress>>,
    /// Action waiting for confirmation.
    confirm: Option<Confirm>,
    /// Mods installed in the mods folder.
    installed: InstalledMods,
    /// Tab in front.
    tab: Tab,
    /// IDs of the queued mods, in order.
    queue: Vec<String>,
    /// Folder that apps are saved in, when known.
    apps_dir: Option<PathBuf>,
    /// Apps saved in that folder.
    saved_apps: InstalledApps,
    /// Index of the selected app.
    app_selected: usize,
}

/// A tab of the window.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    /// Mods.
    Mods,
    /// Apps.
    Apps,
}

/// Result of a finished task.
enum Outcome {
    /// A freshly loaded catalog.
    Catalog(Arc<Manifest>),
    /// ID of an installed mod and what its install did.
    Installed(String, InstallResult),
    /// Mods that were removed.
    Uninstalled(Uninstalled),
    /// A finished or cancelled queue.
    Queue(QueueReport),
    /// A saved app.
    AppSaved(AppInstalled),
}

/// What one run of the download queue did.
#[derive(Default)]
struct QueueReport {
    /// Mods in the queue when it started.
    total: usize,
    /// Mods installed.
    installed: usize,
    /// Name and error of each mod that failed.
    failed: Vec<(String, anyhow::Error)>,
    /// Whether the user cancelled.
    cancelled: bool,
}

impl QueueReport {
    /// Returns the result for the status bar.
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
    /// Delete the kept downloads.
    ClearKept(KeptDownloads),
    /// Uninstall the mods with these IDs.
    Uninstall(Vec<String>),
}

impl Browser {
    /// Creates the state, shows the saved catalog, and starts a refresh.
    fn new(root: Option<PathBuf>, apps_dir: Option<PathBuf>) -> Self {
        let mut browser = Self {
            access: ShareAccess::for_interactive_settings(),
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

    /// Builds the settings screen from the current settings.
    fn settings(&self) -> Screen {
        Screen::Settings(SettingsForm::new(
            self.access.clone(),
            self.root
                .as_deref()
                .map_or_else(String::new, |path| path.display().to_string()),
            "Mods directory",
            "Choose an existing B for Brahmin mod library or another download directory. You can leave it blank to browse the catalog.",
        ).show_viewer_link())
    }

    /// Applies the settings form and refreshes the catalog. Returns whether the settings were
    /// valid.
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

    /// Adds a note about an interrupted install to a status text.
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

    /// Rereads the apps saved in the apps folder.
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

    /// Returns whether a mod is queued.
    fn queued(&self, entry: &Mod) -> bool {
        self.queue.contains(&entry.id)
    }

    /// Replaces the queue and saves it in the mods directory.
    ///
    /// Returns whether it was saved. Opens the settings screen when there is no mods folder.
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

    /// Adds the selected mod to the queue or takes it out.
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

    /// Takes every mod out of the queue.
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

    /// Downloads the queue in order. Mods that are no longer published are dropped first. A mod
    /// leaves the queue once it is installed, and one that fails stays.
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

    /// Returns the apps in the catalog.
    fn apps(&self) -> &[App] {
        self.catalog.as_deref().map_or(&[], |catalog| &catalog.apps)
    }

    /// Returns the selected app.
    fn selected_app(&self) -> Option<&App> {
        self.apps().get(self.app_selected)
    }

    /// Returns an app's row text, with its state on this platform.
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

    /// Returns the apps folder for display.
    fn apps_folder(&self) -> String {
        self.apps_dir.as_deref().map_or_else(
            || "Unknown. Set BRAHMIN_APPS_DIR to choose one.".into(),
            |directory| directory.display().to_string(),
        )
    }

    /// Downloads the selected app.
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

    /// Returns whether a mod is installed and current.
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

    /// Returns the mods folder if it exists. Otherwise records an error for `operation` and opens
    /// the settings screen.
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

    /// Asks for confirmation to delete the kept downloads.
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

    /// Asks for confirmation to uninstall the selected mod.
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

    /// Asks for confirmation to uninstall all unpublished mods.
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

    /// Shows a confirmation.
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

    /// Runs the confirmed action.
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

    /// Drops the action that was waiting for confirmation.
    fn cancel_confirm(&mut self) {
        if let Some(confirm) = self.confirm.take() {
            self.status = match confirm {
                Confirm::ClearKept(_) => "Kept downloads were not changed",
                Confirm::Uninstall(_) => "Nothing was uninstalled",
            }
            .into();
        }
    }

    /// Returns whether a download is running.
    fn downloading(&self) -> bool {
        self.progress.is_some()
    }

    /// Asks the running download to stop.
    fn cancel_download(&mut self) {
        if let Some(progress) = &self.progress {
            progress.cancel();
            self.status = progress.summary();
        }
    }

    /// Returns whether a task is running.
    fn busy(&self) -> bool {
        self.pending.is_some()
    }

    /// Loads the catalog from Proton Drive. Returns false when the settings are invalid, so the
    /// caller can open them.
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

    /// Downloads the selected mod.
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

    /// Runs `work` on a worker thread. `operation` names the task in the error log. Callers check
    /// [`Self::busy`] first.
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

    /// Collects the running task's result and updates the window.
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

    /// Returns the rows for the About screen.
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

    /// Shows a catalog, keeping the selected preset, mod, and app by ID. Returns a status text.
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

    /// Returns the active preset.
    fn active_preset(&self) -> Option<&Preset> {
        self.catalog.as_ref()?.presets.get(self.preset)
    }

    /// Activates a preset and selects its first mod.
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
        // Catalogs from before presets listed their mods match by tag instead.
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

    /// Iterates over the mods in the active preset.
    fn visible_mods(&self) -> impl Iterator<Item = &Mod> {
        self.catalog
            .iter()
            .flat_map(|catalog| self.visible.iter().map(|&index| &catalog.mods[index]))
    }

    /// Returns the selected mod.
    fn selected_mod(&self) -> Option<&Mod> {
        let &index = self.visible.get(self.selected)?;
        self.catalog.as_ref()?.mods.get(index)
    }
}

/// Creates the async runtime for a worker thread.
///
/// # Errors
///
/// Fails when the runtime cannot be started.
fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("starting the downloader runtime")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A refresh keeps the selected preset and mod even when the catalog was reordered and renamed.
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
