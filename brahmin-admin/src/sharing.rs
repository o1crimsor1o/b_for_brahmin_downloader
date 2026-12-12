//! The publisher's main window.
//!
//! [`Sharing`] holds the state of the shared catalog screens and does not depend on egui, so tests
//! can drive it directly. [`Desktop`] draws it and adds the Mod packs screens from
//! [`crate::pack_release_gui`].
//!
//! Drive work runs on one worker thread at a time. [`Sharing::start`] begins a task, and
//! [`Sharing::poll`] collects its result at the start of each frame.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
};

use anyhow::{Context, Result};
#[cfg(feature = "gui")]
use brahmin_core::startup;
use brahmin_core::{
    catalog::{AdminCatalog, CatalogMod},
    presentation::{self, ErrorLog, Herd, Screen, SettingsForm},
    share_settings::ShareAccess,
};
#[cfg(feature = "gui")]
use eframe::egui;

use crate::{
    backup, extra, history, nexus_search, presets, profile_import, publish, remote, selection,
    setup, store,
};

/// Help topics as title and text. Keep the button names in step with the screens.
const HELP: &[(&str, &str)] = &[
    (
        "Send a mod pack to friends",
        "In Manager, choose Save Mod Pack JSON and save the file. In Publisher, open Mod packs, choose Open mod-pack JSON, and pick that file. Choose Preview pack update, approve any executables, then choose Publish pack. Mod packs also manages releases and saves the Windows installer. Players reopen the same installer for updates.",
    ),
    (
        "Set up your Proton Drive folder",
        "In Proton Drive, open sharing for the folder that will hold your downloads. Give anyone with the link Viewer access and copy the whole link, including the part after #.",
    ),
    (
        "Fill in the Proton Drive settings",
        "Open Advanced → Proton Drive settings. Paste that link into the Proton Drive Viewer link field. Leave Share password blank unless you added a separate password in Proton Drive. Public Drive folder is the path to the same folder in your account, for example /my-files/Fallout76_Public. Choose Apply. Changes stay in this session.",
    ),
    (
        "Sign in to upload",
        "In a separate terminal, run proton-drive auth login. Then open Advanced → Legacy Mod Catalog and choose Catalog tools → Check Proton Drive to verify account access and the Viewer link.",
    ),
    (
        "Decide what to publish",
        "Use Add mod to enter the name, version, Nexus Mods URL, and files. In Choose files to share, expand a mod to select individual files, or turn the parent on or off to apply that choice to every file. Standalone files are shared separately.",
    ),
    (
        "Edit a mod in the catalog",
        "Choose Edit mod next to the mod. Change its name, version, Nexus Mods URL, or files, then choose Save mod. The mod keeps its ID and preset memberships. Use Preview catalog update to send the changes live.",
    ),
    (
        "Find a Nexus Mods link",
        "Enter a mod name, then choose Search Nexus Mods. Choose Use link only or Use Nexus details to fill the name, listed version and URL. Confirm the version matches your local files before saving.",
    ),
    (
        "Search options",
        "The app searches Nexus Mods directly and shows up to six results without a key. To use a personal Nexus Mods key, set NEXUS_MODS_API_KEY in your private launch environment. Search in browser opens DuckDuckGo.",
    ),
    (
        "Import a saved profile",
        "In Manager, export the saved profile for Publisher. In Publisher, open Advanced → Legacy Mod Catalog, choose Import saved profile, enter the path to the JSON file Manager saved, and choose Preview import. Disabled mods that are new to the catalog are skipped. Check the preset order, resolve any missing files or matches, and check the list of mods without an NSFW setting. Edit mod changes that setting. Save profile to catalog updates the private catalog. Preview catalog update leads to publishing the public one.",
    ),
    (
        "Manage downloader presets",
        "Choose Edit presets to add a preset, rename it, select its mods, or queue deletion. Mods appear in the order you select them. Review pending changes to undo a preset edit. Deleting a preset removes the group and keeps its mods and files.",
    ),
    (
        "Preview or publish",
        "Catalog tools → Save catalog JSON locally writes fallout76_mods_versions.json beside the private catalog. Use Preview catalog update, then Preview presets only to change the JSON on an existing share. To publish mod files as well, choose Preview files and presets. Review the Publish preview and choose Publish catalog update. Downloaders can refresh to see the update.",
    ),
    (
        "Update or remove a mod",
        "The public catalog follows your selection. Changed files upload to a new path named by their SHA-256, so the live catalog never points at a half-uploaded file. Unshared mods and deselected files are removed from the catalog when you publish. Their files stay on Drive until you move them to Trash.",
    ),
    (
        "Roll back",
        "Before each publish, the outgoing public catalog is saved to the private archive (BRAHMIN_PRIVATE_DIR, default /my-files/Fallout76_Private_Archive). Choose Catalog tools → Restore an earlier public catalog to list saved catalogs, preview one, and publish it again. Rolling back needs every file that catalog uses to still be on Drive. The private catalog is not changed.",
    ),
    (
        "Publish B for Brahmin apps",
        "Add or update an app on the command line: brahmin-admin app-set <catalog.json> <app-id> --name <name> --version <version> --linux <build> --windows <build>. It hashes the builds into the private catalog. Then reopen the publisher with that catalog and choose Preview catalog update. The preview lists app changes, uploads changed builds to apps/<sha256>/, and keeps the old builds until you move them to Trash. brahmin-admin app-unshare removes an app at the next publish.",
    ),
    (
        "Back up and restore the private catalog",
        "Catalog tools → Back up private catalog uploads the saved private catalog to the private archive (BRAHMIN_PRIVATE_DIR, default /my-files/Fallout76_Private_Archive). It checks that the folder is not shared first. Pending preset changes are not saved yet, so publish or discard them first. Download private catalog backup saves a separate admin_catalog.restored-<time>.json file beside the open catalog. Open the publisher with that file to use it.",
    ),
    (
        "Inspect the public share",
        "Catalog tools → View remote catalog files pairs files on Drive with the published JSON and flags files missing from either side. Use Move to Trash to move the selected remote file to Proton Drive Trash. Move unreferenced files to Trash clears mod and app files the catalog no longer uses. The confirmation explains any effect on the catalog. Use Refresh remote files to recheck the share.",
    ),
];

/// State of the shared catalog screens.
struct Sharing {
    /// Path of the private catalog.
    catalog: PathBuf,
    /// Mods folder that uploads come from.
    root: PathBuf,
    /// Private catalog as last read or saved.
    state: AdminCatalog,
    /// Open file selection or mod editor.
    picker: Option<Picker>,
    /// Upload selection to return to after editing one of its mods.
    upload_picker: Option<Picker>,
    /// Current screen.
    view: View,
    /// Preset editor with any unsaved edits.
    presets: presets::Editor,
    /// Contents of the profile path field.
    profile_path: String,
    /// Profile import waiting for approval.
    profile_preview: Option<profile_import::Proposal>,
    /// Publish or rollback waiting for approval.
    publish_preview: Option<publish::PublishPlan>,
    /// Last remote inventory.
    remote: Option<remote::Inventory>,
    /// Remote file waiting for confirmation to be trashed.
    trash_target: Option<remote::TrashTarget>,
    /// Unreferenced files waiting for confirmation to be trashed.
    bulk_trash: Option<Vec<remote::TrashTarget>>,
    /// File names of the catalogs that can be rolled back to.
    saved_catalogs: Vec<String>,
    /// Authenticated path of the public Drive folder.
    drive: String,
    /// Viewer link and password for this session.
    access: ShareAccess,
    /// Errors recorded this session.
    errors: ErrorLog,
    /// Text in the status bar.
    status: String,
    /// Results of the last setup check, one line each.
    setup_results: Option<[String; 3]>,
    /// Name and result channel of the running task.
    task: Option<(&'static str, mpsc::Receiver<Result<TaskOutput>>)>,
    /// Latest progress message of the running task that has not been shown yet.
    progress: Arc<Mutex<Option<String>>>,
}

/// Name of the task that saves a picker. Its errors belong in the picker, which stays open.
const SAVE_PICKER: &str = "Save mod or upload selection";

/// A shared catalog screen.
#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    /// The upload list.
    Upload,
    /// The preset editor.
    Presets,
    /// The saved-profile import.
    ProfileImport,
    /// Approval of a publish or rollback.
    PublishPreview,
    /// The list of saved catalogs.
    Rollback,
    /// The remote file inventory.
    Remote,
}

/// Result of a finished task.
enum TaskOutput {
    /// A message for the status bar.
    Status(String),
    /// Nexus Mods results for the mod editor.
    NexusSearch(nexus_search::Outcome),
    /// A profile import to approve.
    ProfilePreview(Box<profile_import::Proposal>),
    /// A plan to approve.
    PublishPreview(Box<publish::PublishPlan>),
    /// File names of the saved catalogs.
    SavedCatalogs(Vec<String>),
    /// The private catalog after a publish.
    Published(AdminCatalog),
    /// A new remote inventory.
    Remote(remote::Inventory),
    /// How many files moved to Trash, and the inventory reloaded afterwards.
    Trashed(usize, Result<remote::Inventory>),
    /// The private catalog after the open picker was saved.
    Saved(AdminCatalog),
    /// Results of the setup checks.
    Setup([setup::Check; 3]),
}

/// One row in a [`Picker`].
enum Choice {
    /// A mod, whose box covers all its files.
    Mod {
        /// Mod ID.
        id: String,
        /// Mod name.
        name: String,
    },
    /// One file of a mod.
    ModFile {
        /// ID of the mod.
        id: String,
        /// Library path of the file.
        path: String,
    },
    /// Heading of the standalone files.
    Standalone,
    /// A file in the mods folder.
    File(String),
}

/// What a [`Picker`] is for.
enum PickerMode {
    /// Choosing the mods and standalone files to share.
    Upload,
    /// Adding a mod.
    Add,
    /// Editing the mod with this ID.
    Edit(String),
}

/// State of the upload selection and of the mod editor.
struct Picker {
    /// Visible rows.
    rows: Vec<Choice>,
    /// Upload choices by mod ID. Empty in the mod editor.
    mods: BTreeMap<String, selection::UploadMod>,
    /// IDs of the mods whose files are visible.
    expanded: BTreeSet<String>,
    /// Whether the standalone files are visible.
    standalone_open: bool,
    /// Files that can be chosen, relative to the mods folder.
    local: Vec<String>,
    /// Chosen files: standalone files in the upload selection, or the mod's files in the editor.
    files: BTreeSet<String>,
    /// Position of the row used last.
    cursor: usize,
    /// What the picker is for.
    mode: PickerMode,
    /// Contents of the mod name field.
    name: String,
    /// Contents of the version field.
    version: String,
    /// Contents of the Nexus Mods URL field.
    nexus_url: String,
    /// Whether the NSFW box is checked.
    nsfw: bool,
    /// Search results. The result list replaces the editor while there are any.
    nexus_hits: Vec<nexus_search::Hit>,
    /// Text in the status bar while the picker is open.
    status: String,
}

impl Choice {
    /// Returns the row's text.
    fn label(&self) -> &str {
        match self {
            Self::Mod { name, .. } => name,
            Self::ModFile { path, .. } | Self::File(path) => path,
            Self::Standalone => "Standalone files",
        }
    }
}

impl Picker {
    /// Fills the editor from a search result. With `details` false, only the URL is filled.
    fn use_nexus_result(&mut self, index: usize, details: bool) {
        let Some(hit) = self.nexus_hits.get(index) else {
            return;
        };
        self.nexus_url.clone_from(&hit.url);
        if details {
            self.name.clone_from(&hit.title);
            if let Some(version) = &hit.version {
                self.version.clone_from(version);
                self.status =
                    "Nexus Mods details filled. Confirm the version matches your local files."
                        .into();
            } else {
                self.status = "Name and URL filled. Nexus Mods supplied no version.".into();
            }
        } else {
            self.status = "Nexus Mods URL filled. Save mod to keep it.".into();
        }
        self.nexus_hits.clear();
    }

    /// Returns whether this is the mod editor and not the upload selection.
    fn is_mod(&self) -> bool {
        !matches!(self.mode, PickerMode::Upload)
    }

    /// Rebuilds the rows of the upload selection after a choice or expansion changed.
    fn rebuild(&mut self, catalog: &AdminCatalog) {
        self.rows.clear();
        for (id, entry) in &catalog.mods {
            if !self.mods.contains_key(id) {
                continue;
            }
            self.rows.push(Choice::Mod {
                id: id.clone(),
                name: entry.name.clone(),
            });
            if self.expanded.contains(id) {
                self.rows
                    .extend(self.mods[id].files.keys().map(|path| Choice::ModFile {
                        id: id.clone(),
                        path: path.clone(),
                    }));
            }
        }
        self.rows.push(Choice::Standalone);
        if self.standalone_open {
            self.rows
                .extend(self.local.iter().cloned().map(Choice::File));
        }
        self.cursor = self.cursor.min(self.rows.len().saturating_sub(1));
    }

    /// Returns whether a row's box is checked.
    fn checked(&self, choice: &Choice) -> bool {
        match choice {
            Choice::Mod { id, .. } => {
                self.mods[id].shared && self.mods[id].files.values().all(|checked| *checked)
            }
            Choice::ModFile { id, path } => self.mods[id].shared && self.mods[id].files[path],
            Choice::File(path) => self.files.contains(path),
            Choice::Standalone => false,
        }
    }

    /// Returns whether only some of a mod's files are chosen.
    fn mixed(&self, row: &Choice) -> bool {
        match row {
            Choice::Mod { id, .. } => {
                let entry = &self.mods[id];
                entry.shared
                    && entry.files.values().any(|file| *file)
                    && entry.files.values().any(|file| !*file)
            }
            _ => false,
        }
    }

    /// Chooses every file.
    fn select_all_files(&mut self) {
        self.files.extend(self.local.iter().cloned());
    }

    /// Opens or closes a mod or the standalone files.
    fn expand(&mut self, index: usize, catalog: &AdminCatalog) {
        match self.rows.get(index) {
            Some(Choice::Mod { id, .. }) => {
                if !self.expanded.remove(id) {
                    self.expanded.insert(id.clone());
                }
            }
            Some(Choice::Standalone) => self.standalone_open = !self.standalone_open,
            _ => return,
        }
        self.cursor = index;
        self.rebuild(catalog);
    }

    /// Switches a row. For a mod this turns all files off, or all on when none was.
    fn toggle(&mut self, index: usize, catalog: &AdminCatalog) {
        if let Some(choice) = self.rows.get(index) {
            self.cursor = index;
            match choice {
                Choice::Mod { id, .. } => {
                    if let Some(entry) = self.mods.get_mut(id) {
                        let enabled =
                            !(entry.shared && entry.files.values().any(|checked| *checked));
                        entry.shared = enabled;
                        entry
                            .files
                            .values_mut()
                            .for_each(|checked| *checked = enabled);
                    }
                }
                Choice::ModFile { id, path } => {
                    if let Some(entry) = self.mods.get_mut(id) {
                        // The files of an unshared mod are shown as off, so clear their stored
                        // choices before turning one on.
                        if !entry.shared {
                            entry
                                .files
                                .values_mut()
                                .for_each(|checked| *checked = false);
                        }
                        if let Some(enabled) = entry.files.get_mut(path) {
                            *enabled = !*enabled;
                        }
                        entry.shared = entry.files.values().any(|checked| *checked);
                    }
                }
                Choice::File(path) => {
                    if !self.files.remove(path) {
                        self.files.insert(path.clone());
                    }
                }
                Choice::Standalone => self.expand(index, catalog),
            }
        }
    }
}

impl Sharing {
    /// Opens a catalog with settings from the environment.
    ///
    /// # Errors
    ///
    /// Fails when the catalog exists but cannot be read.
    fn open(catalog: &Path, mods_root: &Path) -> Result<Self> {
        Ok(Self {
            catalog: catalog.to_owned(),
            root: mods_root.to_owned(),
            state: store::load_or_create_catalog(catalog)?,
            picker: None,
            upload_picker: None,
            view: View::Upload,
            presets: presets::Editor::default(),
            profile_path: String::new(),
            profile_preview: None,
            publish_preview: None,
            remote: None,
            trash_target: None,
            bulk_trash: None,
            saved_catalogs: Vec::new(),
            access: ShareAccess::for_interactive_settings(),
            errors: ErrorLog::default(),
            drive: std::env::var("BRAHMIN_DRIVE_ROOT")
                .unwrap_or_else(|_| "/my-files/Fallout76_Public".into())
                .trim()
                .to_owned(),
            status: String::new(),
            setup_results: None,
            task: None,
            progress: Arc::default(),
        })
    }

    /// Opens a picker with a freshly read catalog. A mods folder that cannot be read is reported in
    /// the picker.
    ///
    /// # Errors
    ///
    /// Fails when the catalog cannot be read or the mod to edit was removed.
    fn open_picker(&mut self, mode: PickerMode) -> Result<()> {
        let state = store::load_or_create_catalog(&self.catalog)?;
        let mut mods = BTreeMap::new();
        let mut files = BTreeSet::new();
        let mut name = String::new();
        let mut version = "1.0.0".to_owned();
        let mut nexus_url = String::new();
        let mut nsfw = false;
        let mut attachments = Vec::new();
        match &mode {
            PickerMode::Upload => {
                mods.extend(
                    state
                        .mods
                        .iter()
                        .map(|(id, entry)| (id.clone(), selection::UploadMod::from(entry))),
                );
                files = extra::selected_sources(&state);
            }
            PickerMode::Edit(id) => {
                let entry = state
                    .mods
                    .get(id)
                    .context("This mod was removed. Reopen the upload selection.")?;
                name.clone_from(&entry.name);
                version = entry.version.clone().unwrap_or_default();
                nexus_url = entry.nexus_url.clone().unwrap_or_default();
                nsfw = entry.nsfw.unwrap_or(false);
                let upload = self.picker.as_ref().and_then(|picker| picker.mods.get(id));
                for (path, file) in &entry.files {
                    attachments.push(path.clone());
                    if upload
                        .and_then(|entry| entry.files.get(path))
                        .copied()
                        .unwrap_or(file.upload)
                    {
                        files.insert(path.clone());
                    }
                }
            }
            PickerMode::Add => {}
        }
        let (mut local, status) = match extra::browse(&self.root) {
            Ok(paths) => (paths, String::new()),
            Err(error) => (
                Vec::new(),
                self.errors
                    .record("Browse mods directory", &error, &self.access),
            ),
        };
        // The private catalog may live inside the mods folder. Never offer it for upload.
        if let Ok(root) = self.root.canonicalize() {
            for path in [&self.catalog, &store::catalog_lock_path(&self.catalog)] {
                if let Ok(path) = path.canonicalize()
                    && let Ok(relative) = path.strip_prefix(&root)
                {
                    local.retain(|file| Path::new(file) != relative);
                }
            }
        }
        local.extend(files.iter().cloned());
        local.extend(attachments);
        local.sort();
        local.dedup();
        let mut picker = Picker {
            rows: Vec::new(),
            mods,
            expanded: BTreeSet::new(),
            standalone_open: false,
            local,
            files,
            cursor: 0,
            mode,
            name,
            version,
            nexus_url,
            nsfw,
            nexus_hits: Vec::new(),
            status,
        };
        if picker.is_mod() {
            picker.rows = picker.local.iter().cloned().map(Choice::File).collect();
        } else {
            picker.rebuild(&state);
        }
        if matches!(picker.mode, PickerMode::Edit(_)) {
            self.upload_picker = self.picker.take();
        }
        self.state = state;
        self.picker = Some(picker);
        Ok(())
    }

    /// Opens a picker and reports a failure in the status bar.
    fn show_picker(&mut self, mode: PickerMode) {
        if let Err(error) = self.open_picker(mode) {
            self.status = self
                .errors
                .record("Open file selection", &error, &self.access);
        }
    }

    /// Closes the picker, returning to the upload selection if it was opened from there.
    fn cancel_picker(&mut self) {
        self.picker = self.upload_picker.take();
    }

    /// Saves the picker's choices to the private catalog. Newly chosen files are hashed, so this runs
    /// as a task. The picker stays open after a failure.
    fn save(&mut self) {
        let Some(picker) = &self.picker else {
            return;
        };
        let (catalog, root) = (self.catalog.clone(), self.root.clone());
        let files = picker.files.clone();
        let message = "Saving and checking the selected files…";
        if picker.is_mod() {
            let edited_id = match &picker.mode {
                PickerMode::Edit(id) => Some(id.clone()),
                _ => None,
            };
            let name = if picker.name.trim().is_empty() && edited_id.is_none() {
                picker
                    .files
                    .first()
                    .and_then(|path| Path::new(path).file_stem())
                    .and_then(|name| name.to_str())
                    .unwrap_or_default()
                    .to_owned()
            } else {
                picker.name.clone()
            };
            let (version, nexus_url, nsfw) = (
                picker.version.clone(),
                picker.nexus_url.clone(),
                picker.nsfw,
            );
            self.start(SAVE_PICKER, message, move || {
                selection::save_mod(
                    &catalog,
                    &root,
                    selection::ModEdit {
                        existing_id: edited_id.as_deref(),
                        name: &name,
                        version: &version,
                        nexus_url: &nexus_url,
                        nsfw,
                        files: &files,
                    },
                )
                .map(TaskOutput::Saved)
            });
        } else {
            let mods = picker.mods.clone();
            self.start(SAVE_PICKER, message, move || {
                selection::save(&catalog, &root, &mods, &files).map(TaskOutput::Saved)
            });
        }
        if let Some(picker) = &mut self.picker {
            picker.status.clone_from(&self.status);
        }
    }

    /// Closes the picker after its choices were saved and returns a message. An upload selection
    /// that the mod editor was opened from shows the edited mod's new files.
    fn finish_save(&mut self, catalog: AdminCatalog) -> String {
        self.state = catalog;
        let Some(picker) = &self.picker else {
            return "Saved".into();
        };
        let edited_id = match &picker.mode {
            PickerMode::Edit(id) => Some(id.clone()),
            _ => None,
        };
        let status = if picker.is_mod() {
            "Saved mod"
        } else {
            "Saved upload selection"
        };
        self.cancel_picker();
        if let Some(id) = edited_id
            && let Some(upload) = &mut self.picker
            && let Some(entry) = self.state.mods.get(&id)
        {
            let mut updated = selection::UploadMod::from(entry);
            if let Some(previous) = upload.mods.get(&id) {
                updated.shared = previous.shared;
            }
            upload.mods.insert(id, updated);
            upload.rebuild(&self.state);
        }
        status.into()
    }

    /// Searches for the name in the mod editor.
    fn search_nexus(&mut self, in_browser: bool) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        if !picker.is_mod() || self.task.is_some() {
            return;
        }
        let name = picker.name.trim();
        if name.is_empty() {
            picker.status = "Enter a mod name before searching.".into();
            return;
        }
        let name = name.to_owned();
        picker.nexus_hits.clear();
        picker.status = "Searching for Fallout 76 mods…".into();
        self.start(
            "Search Nexus Mods",
            "Searching for Fallout 76 mods…",
            move || {
                let outcome =
                    publisher_runtime()?.block_on(nexus_search::search(&name, in_browser))?;
                Ok(TaskOutput::NexusSearch(outcome))
            },
        );
        if self.task.is_none()
            && let Some(picker) = &mut self.picker
        {
            picker.status.clone_from(&self.status);
        }
    }

    /// Builds the settings screen from the current settings.
    fn settings(&self) -> Screen {
        Screen::Settings(SettingsForm::new(
            self.access.clone(),
            self.drive.clone(),
            "Public Drive folder",
            "Use the authenticated Proton Drive path to the same folder, for example /my-files/Fallout76_Public. Sign in with proton-drive auth login before uploading.",
        ).show_viewer_link())
    }

    /// Applies the settings form and checks the new setup. Returns whether the settings were valid.
    fn apply_settings(&mut self, form: &mut SettingsForm) -> bool {
        let result = form.validate().and_then(|()| {
            crate::drive_path(form.directory.trim())
                .context("Enter the authenticated folder path in Public Drive folder, such as /my-files/Fallout76_Public")?;
            Ok(())
        });
        if let Err(error) = result {
            self.status = self.errors.record("Apply settings", &error, &form.access);
            return false;
        }
        self.drive = form.directory.trim().to_owned();
        if self.access != form.access {
            self.remote = None;
        }
        self.access = form.access.clone();
        self.check_setup();
        true
    }

    /// Checks the settings before a task that writes to Drive. Opens the settings screen and
    /// returns false when they are invalid.
    fn prepare_upload(&mut self, screen: &mut Screen) -> bool {
        let result = self.access.validate(presentation::SETTINGS_LOCATION).and_then(|()| {
            crate::drive_path(&self.drive)
                .context("Open Settings → Public Drive folder and enter the authenticated path, such as /my-files/Fallout76_Public")?;
            Ok(())
        });
        if let Err(error) = result {
            self.status = self.errors.record("Upload", &error, &self.access);
            *screen = self.settings();
            return false;
        }
        true
    }

    /// Returns the rows for the About screen.
    fn about_details(&self) -> [(&str, String); 4] {
        [
            ("Private catalog", self.catalog.display().to_string()),
            ("Mods directory", self.root.display().to_string()),
            ("Public Drive folder", self.drive.clone()),
            (
                "Selected upload files",
                (self
                    .upload_mods()
                    .map(|(_, entry)| entry.files.values().filter(|file| file.upload).count())
                    .sum::<usize>()
                    + self.state.extra_files.len())
                .to_string(),
            ),
        ]
    }

    /// Iterates over the mods that would be published.
    fn upload_mods(&self) -> impl Iterator<Item = (&str, &CatalogMod)> {
        self.state.mods.iter().filter_map(|(id, entry)| {
            (entry.shared && entry.files.values().any(|file| file.upload))
                .then_some((id.as_str(), entry))
        })
    }

    /// Iterates over the apps that would be published.
    fn upload_apps(&self) -> impl Iterator<Item = &brahmin_core::catalog::CatalogApp> {
        self.state
            .apps
            .values()
            .filter(|app| app.shared && !app.files.is_empty())
    }

    /// Returns whether the selection contains anything to upload.
    fn has_upload_files(&self) -> bool {
        self.upload_mods().next().is_some()
            || !self.state.extra_files.is_empty()
            || self.upload_apps().next().is_some()
    }

    /// Opens the saved-profile import.
    fn open_profile_import(&mut self) {
        self.profile_preview = None;
        self.status.clear();
        self.view = View::ProfileImport;
    }

    /// Reads the chosen profile for its preview. This hashes every enabled mod, so it runs as a task.
    fn preview_profile(&mut self) {
        if self.profile_path.trim().is_empty() {
            self.status = "Enter the path to the profile JSON file saved by Manager.".into();
            return;
        }
        self.profile_preview = None;
        let (catalog, profile, root) = (
            self.catalog.clone(),
            PathBuf::from(self.profile_path.trim()),
            self.root.clone(),
        );
        self.start(
            "Preview profile import",
            "Reading the profile and checking its mod files…",
            move || {
                let proposal = profile_import::Proposal::read(&catalog, &profile, &root)?;
                Ok(TaskOutput::ProfilePreview(Box::new(proposal)))
            },
        );
    }

    /// Saves the previewed import, keeping unrelated preset edits.
    fn apply_profile(&mut self) {
        let Some(proposal) = &self.profile_preview else {
            return;
        };
        let mut presets = self.presets.clone();
        match presets
            .rebase(proposal.catalog())
            .and_then(|()| proposal.apply(&self.catalog))
        {
            Ok(catalog) => {
                self.state = catalog;
                self.presets = presets;
                self.profile_preview = None;
                self.view = View::Upload;
                self.status =
                    "Profile imported. Choose Preview catalog update to publish it.".into();
            }
            Err(error) => {
                self.status = self
                    .errors
                    .record("Apply profile import", &error, &self.access)
            }
        }
    }

    /// Opens the preset editor. Unsaved edits are kept.
    fn open_presets(&mut self) {
        match store::load_or_create_catalog(&self.catalog) {
            Ok(catalog) => {
                if self.presets.pending().is_none() {
                    self.presets.discard(&catalog);
                }
                self.state = catalog;
                self.view = View::Presets;
            }
            Err(error) => self.status = self.errors.record("Open presets", &error, &self.access),
        }
    }

    /// Opens the remote inventory and loads it.
    fn show_remote(&mut self, screen: &mut Screen) {
        if let Err(error) = self.access.validate(presentation::SETTINGS_LOCATION) {
            self.status = self
                .errors
                .record("View remote files", &error, &self.access);
            *screen = self.settings();
            return;
        }
        self.view = View::Remote;
        self.trash_target = None;
        self.bulk_trash = None;
        let access = self.access.clone();
        self.start(
            "View remote files",
            "Reading the public Drive folder and catalog…",
            move || {
                let inventory = publisher_runtime()?.block_on(remote::inspect(&access))?;
                Ok(TaskOutput::Remote(inventory))
            },
        );
    }

    /// Asks for confirmation to trash all unreferenced files.
    fn request_bulk_trash(&mut self) {
        let targets = self
            .remote
            .as_ref()
            .map(remote::Inventory::unreferenced)
            .unwrap_or_default();
        if targets.is_empty() {
            self.status = "No unreferenced mod or app files on Drive".into();
        } else {
            self.bulk_trash = Some(targets);
        }
    }

    /// Trashes the confirmed unreferenced files and reloads the inventory.
    fn trash_unreferenced(&mut self) {
        let Some(targets) = self.bulk_trash.take() else {
            return;
        };
        let access = self.access.clone();
        let root = self.drive.clone();
        self.start(
            "Move unreferenced files to Trash",
            "Moving unreferenced files to Proton Drive Trash…",
            move || {
                let runtime = publisher_runtime()?;
                runtime.block_on(remote::trash_all(&targets, &root, &access))?;
                Ok(TaskOutput::Trashed(
                    targets.len(),
                    runtime.block_on(remote::inspect(&access)),
                ))
            },
        );
    }

    /// Loads the saved catalogs. Refused while preset edits are pending, because publishing a
    /// rollback would leave them based on the wrong catalog.
    fn open_rollback(&mut self, screen: &mut Screen) {
        if self.presets.pending().is_some() {
            let error = anyhow::anyhow!(
                "Publish or discard the pending preset changes before rolling back."
            );
            self.status = self.errors.record("Roll back", &error, &self.access);
            return;
        }
        if !self.prepare_upload(screen) {
            return;
        }
        self.start(
            "List saved catalogs",
            "Reading saved catalogs from the private archive…",
            move || {
                let names =
                    publisher_runtime()?.block_on(history::list(&history::private_dir()))?;
                Ok(TaskOutput::SavedCatalogs(names))
            },
        );
    }

    /// Prepares a rollback for approval.
    fn preview_rollback(&mut self, name: String) {
        let (path, drive, access) = (
            self.catalog.clone(),
            self.drive.trim().to_owned(),
            self.access.clone(),
        );
        self.start(
            "Preview rollback",
            "Checking the saved catalog against the share. Nothing is written yet…",
            move || {
                let catalog = store::load_or_create_catalog(&path)?;
                let plan = publisher_runtime()?
                    .block_on(publish::preview_rollback(catalog, &drive, &access, &name))?;
                Ok(TaskOutput::PublishPreview(Box::new(plan)))
            },
        );
    }

    /// Trashes the confirmed file and reloads the inventory.
    fn trash_remote(&mut self) {
        let Some(target) = self.trash_target.take() else {
            return;
        };
        let access = self.access.clone();
        let root = self.drive.clone();
        self.start(
            "Move remote file to Trash",
            "Moving the file to Proton Drive Trash…",
            move || {
                let runtime = publisher_runtime()?;
                runtime.block_on(target.trash(&root, &access))?;
                Ok(TaskOutput::Trashed(
                    1,
                    runtime.block_on(remote::inspect(&access)),
                ))
            },
        );
    }

    /// Shows an inventory and records its manifest error, if any.
    fn apply_inventory(&mut self, mut inventory: remote::Inventory) {
        if let Some(error) = inventory.manifest_error.take() {
            self.errors
                .record("Read remote catalog", &error, &self.access);
        }
        self.remote = Some(inventory);
    }

    /// Returns whether there are presets to publish.
    fn can_publish_presets(&self) -> bool {
        self.presets.pending().is_some() || !self.state.mod_lists.is_empty()
    }

    /// Returns whether there is anything to publish.
    fn can_publish(&self) -> bool {
        self.can_publish_presets() || self.has_upload_files()
    }

    /// Writes the public manifest beside the private catalog, including unsaved preset edits.
    fn generate(&mut self) {
        let (path, root, draft) = (
            self.catalog.clone(),
            self.root.clone(),
            self.presets.pending().cloned(),
        );
        self.start(
            "Save local JSON",
            "Saving a local copy of the public catalog…",
            move || {
                let mut catalog = store::load_or_create_catalog(&path)?;
                if let Some(draft) = draft {
                    draft.apply(&mut catalog)?;
                }
                let output = selection::export_catalog_manifest(&catalog, &path, &root)?;
                Ok(TaskOutput::Status(format!("Saved {}", output.display())))
            },
        );
    }

    /// Prepares a publish for approval. With `include_files` false, only presets change.
    fn preview_upload(&mut self, include_files: bool) {
        let (path, root, drive, access, draft) = (
            self.catalog.clone(),
            self.root.clone(),
            self.drive.trim().to_owned(),
            self.access.clone(),
            self.presets.pending().cloned(),
        );
        self.start(
            "Preview publish",
            "Preparing the publish preview. Nothing is written yet…",
            move || {
                let mut catalog = store::load_or_create_catalog(&path)?;
                if let Some(draft) = &draft {
                    draft.apply(&mut catalog)?;
                }
                let plan = publisher_runtime()?.block_on(publish::preview(
                    catalog,
                    &root,
                    &drive,
                    &access,
                    include_files,
                ))?;
                Ok(TaskOutput::PublishPreview(Box::new(plan)))
            },
        );
    }

    /// Drops the plan that was waiting for approval.
    fn cancel_publish_preview(&mut self) {
        self.publish_preview = None;
        self.view = View::Upload;
        self.status = "Publish cancelled. Nothing was written.".into();
    }

    /// Publishes the approved plan. Preset edits are saved to the private catalog once the publish
    /// succeeds.
    fn publish_previewed(&mut self) {
        let Some(plan) = self.publish_preview.take() else {
            return;
        };
        self.view = View::Upload;
        let (path, access, draft) = (
            self.catalog.clone(),
            self.access.clone(),
            self.presets.pending().cloned(),
        );
        let updates = Arc::clone(&self.progress);
        self.start(
            "Publish catalog update",
            "Uploading the previewed changes and verifying public copies…",
            move || {
                let mut report = |message| {
                    if let Ok(mut latest) = updates.lock() {
                        *latest = Some(message);
                    }
                };
                let _lock = draft.as_ref().map(|_| store::lock_catalog(&path)).transpose()?;
                let mut catalog = store::load_or_create_catalog(&path)?;
                if let Some(draft) = &draft {
                    draft.apply(&mut catalog)?;
                }
                anyhow::ensure!(
                    &catalog == plan.catalog(),
                    "The private catalog changed after the preview. Preview again before publishing."
                );
                publisher_runtime()?.block_on(publish::execute(&plan, &access, &mut report))?;
                if draft.is_some() {
                    store::save_catalog(&path, &catalog)
                        .context("The public catalog was uploaded, but saving the private preset lists failed. Retry to save the draft.")?;
                }
                Ok(TaskOutput::Published(catalog))
            },
        );
    }

    /// Checks the Drive setup.
    fn check_setup(&mut self) {
        let (drive, access) = (self.drive.clone(), self.access.clone());
        self.setup_results = None;
        self.start(
            "Check Proton Drive",
            "Checking Proton Drive setup…",
            move || {
                Ok(TaskOutput::Setup(
                    publisher_runtime()?.block_on(setup::run(&drive, &access)),
                ))
            },
        );
    }

    /// Uploads the saved private catalog to the private archive. Unpublished preset changes are not saved yet, so they
    /// are not in the backup.
    fn backup_catalog(&mut self) {
        let (path, drive) = (self.catalog.clone(), self.drive.trim().to_owned());
        let pending = self.presets.pending().is_some();
        self.start(
            "Back up catalog",
            "Backing up the private catalog to the private archive…",
            move || {
                let private = history::private_dir();
                let remote =
                    publisher_runtime()?.block_on(backup::upload(&path, &drive, &private))?;
                let note = if pending {
                    " Pending preset changes are not saved yet, so they are not in the backup."
                } else {
                    ""
                };
                Ok(TaskOutput::Status(format!(
                    "Backed up the private catalog to {remote}.{note}"
                )))
            },
        );
    }

    /// Downloads the private archive's catalog backup to a new file beside the open catalog. The open catalog is
    /// never replaced.
    fn restore_catalog(&mut self) {
        let drive = self.drive.trim().to_owned();
        let folder = self
            .catalog
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        self.start(
            "Download catalog backup",
            "Downloading the catalog backup from the private archive…",
            move || {
                let stamp = selection::timestamp()?.replace(':', "-");
                let destination = folder.join(format!("admin_catalog.restored-{stamp}.json"));
                publisher_runtime()?.block_on(backup::restore(
                    &destination,
                    &drive,
                    &history::private_dir(),
                ))?;
                Ok(TaskOutput::Status(format!(
                    "Downloaded the catalog backup to {}. To use the backup, reopen the publisher with that file.",
                    destination.display()
                )))
            },
        );
    }

    /// Runs `work` on a worker thread. Does nothing when a task is already running. `operation`
    /// names the task in the error log.
    fn start(
        &mut self,
        operation: &'static str,
        status: &str,
        work: impl FnOnce() -> Result<TaskOutput> + Send + 'static,
    ) {
        if self.task.is_some() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        match std::thread::Builder::new()
            .name("brahmin-publisher".into())
            .spawn(move || {
                let _ = sender.send(work());
            }) {
            Ok(_) => {
                self.status = status.into();
                self.task = Some((operation, receiver));
            }
            Err(error) => self.status = self.errors.record(operation, &error.into(), &self.access),
        }
    }

    /// Collects the running task's result and updates the screens.
    fn poll(&mut self) {
        let Some((operation, task)) = &self.task else {
            return;
        };
        let operation = *operation;
        let status = match task.try_recv() {
            Ok(Ok(TaskOutput::Status(status))) => status,
            Ok(Ok(TaskOutput::NexusSearch(outcome))) => match outcome {
                nexus_search::Outcome::Results(hits) if hits.is_empty() => {
                    "No Fallout 76 Nexus Mods pages found. Try a more specific mod name.".into()
                }
                nexus_search::Outcome::Results(hits) => {
                    let status = format!(
                        "{} Nexus Mods results. Choose a link to fill the URL field.",
                        hits.len()
                    );
                    if let Some(picker) = &mut self.picker {
                        picker.nexus_hits = hits;
                    }
                    status
                }
                nexus_search::Outcome::BrowserOpened => {
                    "DuckDuckGo opened in your browser. Copy the mod link into Nexus Mods URL."
                        .into()
                }
            },
            Ok(Ok(TaskOutput::SavedCatalogs(names))) => {
                let status = if names.is_empty() {
                    format!(
                        "No saved catalogs in {}. One is saved before each publish.",
                        history::private_dir()
                    )
                } else {
                    format!("{} saved catalogs. Choose one to preview.", names.len())
                };
                self.saved_catalogs = names;
                self.view = View::Rollback;
                status
            }
            Ok(Ok(TaskOutput::ProfilePreview(proposal))) => {
                let status = if proposal.can_apply() {
                    "Review the preview, then apply to save to your private catalog."
                } else {
                    "Fix the listed issues, then preview the import again."
                };
                self.profile_preview = Some(*proposal);
                status.into()
            }
            Ok(Ok(TaskOutput::PublishPreview(plan))) => {
                self.publish_preview = Some(*plan);
                self.view = View::PublishPreview;
                "Review the publish preview. Nothing has been written yet.".into()
            }
            Ok(Ok(TaskOutput::Published(catalog))) => {
                self.presets.discard(&catalog);
                self.state = catalog;
                self.remote = None;
                "Upload verified and public JSON published".into()
            }
            Ok(Ok(TaskOutput::Remote(inventory))) => {
                self.apply_inventory(inventory);
                "Remote view refreshed".into()
            }
            Ok(Ok(TaskOutput::Trashed(count, Ok(inventory)))) => {
                self.apply_inventory(inventory);
                format!("{} moved to Proton Drive Trash", moved_files(count))
            }
            Ok(Ok(TaskOutput::Trashed(count, Err(error)))) => {
                self.remote = None;
                self.errors
                    .record("Refresh after moving file to Trash", &error, &self.access);
                format!(
                    "{} moved to Trash. Refresh remote files to reload the inventory.",
                    moved_files(count)
                )
            }
            Ok(Ok(TaskOutput::Saved(catalog))) => self.finish_save(catalog),
            Ok(Ok(TaskOutput::Setup(checks))) => {
                let mut labels = setup::LABELS.into_iter();
                let mut passed = true;
                self.setup_results = Some(checks.map(|check| {
                    let label = labels.next().expect("one label per setup check");
                    let outcome = match check {
                        setup::Check::Passed(message) => message,
                        setup::Check::Failed(message, error) => {
                            passed = false;
                            self.errors.record(label, &error, &self.access);
                            message
                        }
                        setup::Check::Skipped => "Skipped",
                    };
                    format!("{label} · {outcome}")
                }));
                if passed {
                    "Proton Drive setup verified".into()
                } else {
                    "Proton Drive setup needs attention. See Error log for details.".into()
                }
            }
            Ok(Err(error)) => {
                let status = self.errors.record(operation, &error, &self.access);
                if operation == SAVE_PICKER
                    && let Some(picker) = &mut self.picker
                {
                    picker.status.clone_from(&status);
                }
                status
            }
            Err(mpsc::TryRecvError::Disconnected) => self.errors.record(
                operation,
                &anyhow::anyhow!("The worker stopped unexpectedly"),
                &self.access,
            ),
            Err(mpsc::TryRecvError::Empty) => {
                if let Ok(mut progress) = self.progress.lock()
                    && let Some(message) = progress.take()
                {
                    self.status = message;
                }
                return;
            }
        };
        if operation == "Search Nexus Mods"
            && let Some(picker) = &mut self.picker
        {
            picker.status.clone_from(&status);
        }
        self.status = status;
        self.task = None;
        // Drop a message that arrived after the last check, so the next task does not show it.
        self.progress = Arc::default();
    }
}

/// Creates the async runtime for a worker thread.
///
/// # Errors
///
/// Fails when the runtime cannot be started.
fn publisher_runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("starting publisher runtime")
}

/// Returns "File" or a count of files, for the start of a sentence.
fn moved_files(count: usize) -> String {
    if count == 1 {
        "File".into()
    } else {
        format!("{count} files")
    }
}

/// Opens the window and returns when it is closed.
///
/// # Errors
///
/// Fails when the catalog cannot be read or the window cannot be opened.
#[cfg(feature = "gui")]
pub fn gui(catalog: &Path, mods_root: &Path) -> Result<()> {
    let app = Sharing::open(catalog, mods_root)?;
    let icon = egui::IconData {
        rgba: startup::GUI_LOGO_RGBA.to_vec(),
        width: startup::GUI_LOGO_SIZE as u32,
        height: startup::GUI_LOGO_SIZE as u32,
    };
    eframe::run_native(
        "B for Brahmin Publisher",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([1020.0, 730.0])
                .with_min_inner_size([620.0, 520.0])
                .with_app_id("brahmin-admin-gui")
                .with_icon(icon),
            ..Default::default()
        },
        Box::new(move |context| {
            presentation::gui_style(&context.egui_ctx);
            let pack_releases = crate::pack_release_gui::PackReleases::new(&app.drive);
            Ok(Box::new(Desktop {
                app,
                confirm: false,
                pack_releases,
                show_packs: true,
                screen: Screen::Main,
                herd: Herd::new(),
                logo: context.egui_ctx.load_texture(
                    "brahmin-logo",
                    egui::ColorImage::from_rgba_unmultiplied(
                        [startup::GUI_LOGO_SIZE; 2],
                        startup::GUI_LOGO_RGBA,
                    ),
                    egui::TextureOptions::LINEAR,
                ),
            }))
        }),
    )
    .map_err(|error| anyhow::anyhow!("opening desktop GUI: {error}"))
}

/// The window: both groups of screens with the shared header and status bar.
#[cfg(feature = "gui")]
struct Desktop {
    /// The shared catalog screens.
    app: Sharing,
    /// Whether the choice of what to preview is shown.
    confirm: bool,
    /// The Mod packs screens.
    pack_releases: crate::pack_release_gui::PackReleases,
    /// Whether the Mod packs screens are in front.
    show_packs: bool,
    /// Current top-level screen.
    screen: Screen,
    /// Animation in the status bar.
    herd: Herd,
    /// Logo in the header.
    logo: egui::TextureHandle,
}

#[cfg(feature = "gui")]
impl eframe::App for Desktop {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        presentation::gui_clear_color()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let Self {
            app,
            confirm,
            pack_releases,
            show_packs,
            screen,
            herd,
            logo,
        } = self;
        app.poll();
        let status = app
            .picker
            .as_ref()
            .map_or(app.status.as_str(), |picker| &picker.status);
        presentation::gui_status(ui, herd, if status.is_empty() { "Ready" } else { status });
        if !matches!(screen, Screen::Errors)
            && (!*show_packs || matches!(screen, Screen::Settings(_)))
        {
            let height = (ui.available_height() * 0.25).clamp(44.0, 120.0);
            egui::Panel::bottom("publisher_errors")
                .resizable(false)
                .exact_size(height)
                .show(ui, |ui| app.errors.gui(ui));
        }
        if app.task.is_some() && ui.ctx().input(|input| input.viewport().close_requested()) {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        presentation::gui_brand(ui, logo, "Publisher");
        let busy = app.task.is_some() || pack_releases.busy();
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                let main = matches!(screen, Screen::Main);
                if ui
                    .selectable_label(main && *show_packs, "Mod packs")
                    .clicked()
                {
                    *show_packs = true;
                    *screen = Screen::Main;
                    *confirm = false;
                }
                ui.menu_button("Advanced", |ui| {
                    if ui
                        .selectable_label(main && !*show_packs, "Legacy Mod Catalog")
                        .clicked()
                    {
                        *show_packs = false;
                        *screen = Screen::Main;
                        ui.close();
                    }
                });
                if ui
                    .selectable_label(
                        matches!(screen, Screen::Settings(_)),
                        "Proton Drive settings",
                    )
                    .clicked()
                    && !matches!(screen, Screen::Settings(_))
                {
                    *screen = app.settings();
                }
                ui.menu_button("Help", |ui| {
                    for (label, destination) in [
                        ("Publisher help", Screen::Help),
                        ("Error log", Screen::Errors),
                        ("About", Screen::About),
                    ] {
                        if ui.button(label).clicked() {
                            *screen = destination;
                            ui.close();
                        }
                    }
                });
            });
        });
        if !matches!(screen, Screen::Main) {
            *confirm = false;
        }
        match screen {
            Screen::Settings(form) => {
                if form.gui(ui) {
                    let previous_drive = app.drive.clone();
                    if app.apply_settings(form) {
                        pack_releases.update_settings(&previous_drive, &app.drive);
                        *screen = Screen::Main;
                    }
                }
                return;
            }
            Screen::Errors => {
                app.errors.gui(ui);
                return;
            }
            Screen::Help => {
                presentation::gui_help(ui, HELP);
                return;
            }
            Screen::About => {
                presentation::gui_about(ui, &app.about_details());
                return;
            }
            Screen::Main => {}
        }
        if *show_packs {
            pack_releases.show(ui, &app.access);
            if let Some(path) = pack_releases.take_profile() {
                *show_packs = false;
                app.open_profile_import();
                app.profile_path = path.to_string_lossy().into_owned();
                app.preview_profile();
            }
            return;
        }
        match app.view {
            View::ProfileImport => {
                presentation::gui_heading(ui, "Import a saved profile");
                ui.label("Import a saved Manager profile into the private mod catalog.");
                ui.label(format!("Mods directory: {}", app.root.display()));
                let label = ui.label("Manager JSON file");
                // The path must stay the one that a running preview was started with.
                let idle = app.task.is_none();
                if ui
                    .add_enabled(
                        idle,
                        presentation::gui_text_input(&mut app.profile_path)
                            .hint_text("b_for_brahmin_export.json")
                            .desired_width(ui.available_width().min(720.0)),
                    )
                    .labelled_by(label.id)
                    .changed()
                {
                    app.profile_preview = None;
                    app.status.clear();
                }
                let mut preview_selected = false;
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Back to mod catalog").clicked() {
                        app.view = View::Upload;
                        app.profile_preview = None;
                    }
                    if ui.add_enabled(idle, egui::Button::new("Browse…")).clicked()
                        && let Some(path) = rfd::FileDialog::new()
                            .set_title("Choose a Manager export")
                            .add_filter("Manager JSON", &["json"])
                            .pick_file()
                    {
                        if let Some(path) = path.to_str() {
                            app.profile_path = path.to_owned();
                            preview_selected = true;
                        } else {
                            app.status = "The profile path must be valid UTF-8.".into();
                        }
                    }
                    if ui
                        .add_enabled(
                            idle && !app.profile_path.trim().is_empty(),
                            egui::Button::new("Preview import"),
                        )
                        .clicked()
                    {
                        preview_selected = true;
                    }
                    if ui
                        .add_enabled(
                            app.profile_preview
                                .as_ref()
                                .is_some_and(profile_import::Proposal::can_apply),
                            egui::Button::new("Save profile to catalog"),
                        )
                        .clicked()
                    {
                        app.apply_profile();
                    }
                });
                if preview_selected {
                    let path = PathBuf::from(app.profile_path.trim());
                    if store::read_json::<serde_json::Value>(&path)
                        .is_ok_and(|document| profile_import::is_pack_draft(&document))
                    {
                        pack_releases.open_draft(path);
                        *show_packs = true;
                        app.view = View::Upload;
                        app.profile_preview = None;
                    } else {
                        app.preview_profile();
                    }
                }
                if let Some(preview) = &app.profile_preview {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for line in &preview.lines {
                            ui.label(line);
                        }
                    });
                }
                return;
            }
            View::PublishPreview => {
                presentation::gui_heading(ui, "Publish preview");
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            app.task.is_none(),
                            egui::Button::new("Publish catalog update"),
                        )
                        .clicked()
                    {
                        app.publish_previewed();
                    }
                    if ui.button("Cancel").clicked() {
                        app.cancel_publish_preview();
                    }
                });
                if let Some(plan) = &app.publish_preview {
                    egui::ScrollArea::vertical()
                        .id_salt("publish_preview")
                        .show(ui, |ui| {
                            for line in &plan.lines {
                                ui.label(line);
                            }
                        });
                }
                return;
            }
            View::Presets => {
                if ui.button("Back to mod catalog").clicked() {
                    app.view = View::Upload;
                }
                if let Err(error) = app.presets.gui(ui, &app.state) {
                    app.status = app.errors.record("Edit preset", &error, &app.access);
                }
                return;
            }
            View::Rollback => {
                presentation::gui_heading(ui, "Roll back the public catalog");
                if ui.button("Back to mod catalog").clicked() {
                    app.view = View::Upload;
                }
                if app.saved_catalogs.is_empty() {
                    ui.label("No saved catalogs. One is saved to the private archive before each publish.");
                }
                let mut chosen = None;
                egui::ScrollArea::vertical()
                    .id_salt("saved_catalogs")
                    .show(ui, |ui| {
                        for name in &app.saved_catalogs {
                            ui.horizontal(|ui| {
                                ui.label(name);
                                if ui
                                    .add_enabled(app.task.is_none(), egui::Button::new("Preview"))
                                    .clicked()
                                {
                                    chosen = Some(name.clone());
                                }
                            });
                        }
                    });
                if let Some(name) = chosen {
                    app.preview_rollback(name);
                }
                return;
            }
            View::Remote => {
                if let Some(targets) = &app.bulk_trash {
                    presentation::gui_heading(
                        ui,
                        format!("Move {} unreferenced files to Trash?", targets.len()),
                    );
                    ui.label("The published catalog no longer uses these files. Saved catalogs that use them can no longer be rolled back to until you restore them from Trash.");
                    let mut confirmed = false;
                    let mut cancelled = false;
                    ui.horizontal_wrapped(|ui| {
                        confirmed = ui.button("Move all to Trash").clicked();
                        cancelled = ui.button("Cancel").clicked();
                    });
                    egui::ScrollArea::vertical()
                        .id_salt("bulk_trash")
                        .show(ui, |ui| {
                            for target in targets {
                                ui.label(&target.label);
                            }
                        });
                    if confirmed {
                        app.trash_unreferenced();
                    } else if cancelled {
                        app.bulk_trash = None;
                    }
                    return;
                }
                if let Some(target) = &app.trash_target {
                    presentation::gui_heading(ui, "Move remote file to Trash?");
                    ui.label(&target.label);
                    ui.label(target.impact);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Move to Trash").clicked() {
                            app.trash_remote();
                        }
                        if ui.button("Cancel").clicked() {
                            app.trash_target = None;
                        }
                    });
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Back to mod catalog").clicked() {
                        app.view = View::Upload;
                    }
                    if ui
                        .add_enabled(
                            app.task.is_none(),
                            egui::Button::new("Refresh remote files"),
                        )
                        .clicked()
                    {
                        app.show_remote(screen);
                    }
                    if ui
                        .add_enabled(
                            app.task.is_none() && app.remote.is_some(),
                            egui::Button::new("Move unreferenced files to Trash…"),
                        )
                        .clicked()
                    {
                        app.request_bulk_trash();
                    }
                });
                if let Some(inventory) = &app.remote {
                    app.trash_target = inventory.gui(ui, app.task.is_none());
                } else {
                    ui.label("Remote inventory has not loaded.");
                }
                return;
            }
            View::Upload => {}
        }
        if let Some(picker) = &mut app.picker {
            if app.task.is_some() {
                ui.label(&picker.status);
                return;
            }
            if !picker.nexus_hits.is_empty() {
                presentation::gui_heading(ui, "Fallout 76 Nexus Mods results");
                if ui.button("Back to mod editor").clicked() {
                    picker.nexus_hits.clear();
                    return;
                }
                let mut selected = None;
                egui::ScrollArea::vertical()
                    .id_salt("nexus_search_results")
                    .show(ui, |ui| {
                        for (index, hit) in picker.nexus_hits.iter().enumerate() {
                            ui.push_id(index, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.hyperlink_to(&hit.title, &hit.url);
                                    ui.label(
                                        hit.version.as_deref().unwrap_or("Version unavailable"),
                                    );
                                    if ui.button("Use link only").clicked() {
                                        selected = Some((index, false));
                                    }
                                    if ui.button("Use Nexus details").clicked() {
                                        selected = Some((index, true));
                                    }
                                });
                            });
                        }
                    });
                if let Some((index, details)) = selected {
                    picker.use_nexus_result(index, details);
                }
                return;
            }
            ui.label(app.root.display().to_string());
            if picker.is_mod() {
                presentation::gui_heading(
                    ui,
                    if matches!(picker.mode, PickerMode::Edit(_)) {
                        "Edit mod"
                    } else {
                        "Add mod"
                    },
                );
                let field_width = (ui.available_width() - 160.0).max(140.0);
                egui::Grid::new("mod_fields")
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        for (label, value, hint, width) in [
                            (
                                "Mod name",
                                &mut picker.name,
                                "Uses first selected filename if blank",
                                720.0,
                            ),
                            ("Version", &mut picker.version, "e.g. 1.0.0", 240.0),
                            (
                                "Nexus Mods URL",
                                &mut picker.nexus_url,
                                "https://www.nexusmods.com/…",
                                720.0,
                            ),
                        ] {
                            let label = ui.label(label);
                            ui.add(
                                presentation::gui_text_input(value)
                                    .hint_text(hint)
                                    .desired_width(field_width.min(width)),
                            )
                            .labelled_by(label.id);
                            ui.end_row();
                        }
                    });
                ui.checkbox(&mut picker.nsfw, "NSFW (adult content)");
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!(
                        "{} of {} files selected",
                        picker.files.len(),
                        picker.rows.len()
                    ));
                    if ui
                        .add_enabled(
                            picker.files.len() < picker.rows.len(),
                            egui::Button::new("Select all"),
                        )
                        .clicked()
                    {
                        picker.select_all_files();
                    }
                    if ui
                        .add_enabled(!picker.files.is_empty(), egui::Button::new("Deselect all"))
                        .clicked()
                    {
                        picker.files.clear();
                    }
                });
            }
            let search = picker.is_mod()
                && (ui
                    .button("Search Nexus Mods")
                    .on_hover_text("S when no text field is focused")
                    .clicked()
                    || (!ui.ctx().egui_wants_keyboard_input()
                        && ui.input(|input| input.key_pressed(egui::Key::S))));
            let browser = picker.is_mod() && ui.button("Search in browser").clicked();
            if search || browser {
                app.search_nexus(browser);
                return;
            }
            let mut save = false;
            let mut cancel = false;
            let mut toggle = None;
            let mut expand = None;
            let mut edit = None;
            ui.horizontal_wrapped(|ui| {
                let label = if picker.is_mod() {
                    "Save mod"
                } else {
                    "Save upload selection"
                };
                save = ui
                    .add_enabled(
                        !matches!(picker.mode, PickerMode::Add) || !picker.files.is_empty(),
                        egui::Button::new(label),
                    )
                    .clicked();
                cancel = ui.button("Cancel").clicked();
            });
            egui::ScrollArea::vertical()
                .id_salt(if picker.is_mod() {
                    "mod_files"
                } else {
                    "upload_tree"
                })
                .show(ui, |ui| {
                    for (index, row) in picker.rows.iter().enumerate() {
                        ui.push_id(index, |ui| {
                            ui.horizontal_wrapped(|ui| match row {
                                Choice::Mod { id, .. } => {
                                    let open = picker.expanded.contains(id);
                                    if ui
                                        .button(if open { "▾" } else { "▸" })
                                        .on_hover_text(if open {
                                            "Collapse files"
                                        } else {
                                            "Expand files"
                                        })
                                        .clicked()
                                    {
                                        expand = Some(index);
                                    }
                                    let entry = &picker.mods[id];
                                    let selected = if entry.shared {
                                        entry.files.values().filter(|enabled| **enabled).count()
                                    } else {
                                        0
                                    };
                                    let mut checked = picker.checked(row);
                                    let label = format!(
                                        "{} · {selected}/{} files",
                                        row.label(),
                                        entry.files.len()
                                    );
                                    if ui
                                        .add(
                                            egui::Checkbox::new(&mut checked, label)
                                                .indeterminate(picker.mixed(row)),
                                        )
                                        .changed()
                                    {
                                        toggle = Some(index);
                                    }
                                    if ui.button("Edit mod").clicked() {
                                        edit = Some(id.clone());
                                    }
                                }
                                Choice::Standalone => {
                                    let arrow = if picker.standalone_open { "▾" } else { "▸" };
                                    if ui.button(format!("{arrow} Standalone files")).clicked() {
                                        expand = Some(index);
                                    }
                                }
                                Choice::ModFile { .. } | Choice::File(_) => {
                                    if !picker.is_mod() {
                                        ui.add_space(29.0);
                                    }
                                    let mut checked = picker.checked(row);
                                    if ui.checkbox(&mut checked, row.label()).changed() {
                                        toggle = Some(index);
                                    }
                                }
                            });
                        });
                    }
                });
            if let Some(index) = toggle {
                picker.toggle(index, &app.state);
            }
            if let Some(index) = expand {
                picker.expand(index, &app.state);
            }
            if save {
                app.save();
            } else if cancel {
                app.cancel_picker();
            } else if let Some(id) = edit {
                app.show_picker(PickerMode::Edit(id));
            }
            return;
        }

        presentation::gui_heading(ui, "Mod catalog");
        ui.add_enabled_ui(app.task.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Import saved profile…").clicked() {
                    *confirm = false;
                    app.open_profile_import();
                }
                if ui.button("Add mod…").clicked() {
                    *confirm = false;
                    app.show_picker(PickerMode::Add);
                }
                if ui.button("Choose files to share…").clicked() {
                    *confirm = false;
                    app.show_picker(PickerMode::Upload);
                }
                if ui.button("Edit presets…").clicked() {
                    *confirm = false;
                    app.open_presets();
                }
                if ui
                    .add_enabled(
                        app.can_publish(),
                        egui::Button::new("Preview catalog update…"),
                    )
                    .clicked()
                {
                    *confirm = app.prepare_upload(screen);
                }
                ui.menu_button("Catalog tools", |ui| {
                    for (label, action) in [
                        (
                            "Save catalog JSON locally",
                            Sharing::generate as fn(&mut Sharing),
                        ),
                        ("Check Proton Drive", Sharing::check_setup),
                        ("Back up private catalog", Sharing::backup_catalog),
                        ("Download private catalog backup", Sharing::restore_catalog),
                    ] {
                        if ui.button(label).clicked() {
                            *confirm = false;
                            action(app);
                            ui.close();
                        }
                    }
                    if ui.button("View remote catalog files").clicked() {
                        *confirm = false;
                        app.show_remote(screen);
                        ui.close();
                    }
                    if ui.button("Restore an earlier public catalog…").clicked() {
                        *confirm = false;
                        app.open_rollback(screen);
                        ui.close();
                    }
                });
            });
            if *confirm {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("Choose what to preview for {}", app.drive));
                    if app.can_publish_presets() {
                        if ui.button("Preview presets only").clicked() {
                            app.preview_upload(false);
                            *confirm = false;
                        }
                        if ui
                            .add_enabled(
                                app.has_upload_files(),
                                egui::Button::new("Preview files and presets"),
                            )
                            .clicked()
                        {
                            app.preview_upload(true);
                            *confirm = false;
                        }
                    } else if ui.button("Preview files and catalog").clicked() {
                        app.preview_upload(true);
                        *confirm = false;
                    }
                    if ui.button("Cancel").clicked() {
                        *confirm = false;
                    }
                });
            }
        });
        if let Some(results) = &app.setup_results {
            for result in results {
                ui.label(result);
            }
        }
        ui.separator();
        if let Some(draft) = app.presets.pending() {
            ui.collapsing(
                format!("{} pending preset changes", draft.changes().len()),
                |ui| {
                    for (_, change) in draft.changes() {
                        ui.label(change);
                    }
                },
            );
        }
        if !app.has_upload_files() {
            ui.label("Select upload files or add a mod.");
        }
        let mut edit = None;
        egui::ScrollArea::vertical()
            .id_salt("upload_list")
            .show(ui, |ui| {
                for (id, entry) in app.upload_mods() {
                    ui.push_id(id, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let count = entry.files.values().filter(|file| file.upload).count();
                            ui.collapsing(
                                format!("{} · {count} selected files", entry.name),
                                |ui| {
                                    for (path, _) in
                                        entry.files.iter().filter(|(_, file)| file.upload)
                                    {
                                        ui.label(format!("mods/{path}"));
                                    }
                                },
                            );
                            if ui
                                .add_enabled(app.task.is_none(), egui::Button::new("Edit mod"))
                                .clicked()
                            {
                                edit = Some(id.to_owned());
                            }
                        });
                    });
                }
                for path in app.state.extra_files.keys() {
                    ui.label(format!("extra/{path}"));
                }
                for entry in app.upload_apps() {
                    ui.collapsing(
                        format!("{} · {} app builds", entry.name, entry.files.len()),
                        |ui| {
                            for file in &entry.files {
                                ui.label(&file.filename);
                            }
                        },
                    );
                }
            });
        if let Some(id) = edit {
            *confirm = false;
            app.show_picker(PickerMode::Edit(id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Waits for the running task and applies its result.
    fn finish_task(app: &mut Sharing) {
        while app.task.is_some() {
            app.poll();
            std::thread::yield_now();
        }
    }

    /// Previewing a profile saves nothing, applying it adds the preset, and the export file is not
    /// changed.
    #[test]
    fn imports_a_saved_profile_only_after_apply() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let catalog = temp.path().join("admin_catalog.json");
        let profile = temp.path().join("b_for_brahmin_export.json");
        std::fs::write(temp.path().join("example.ba2"), b"example archive")?;
        let contents = br#"{
            "schema_version": 1,
            "profile_name": "Example profile",
            "mods_root_dir": "/manager/library",
            "mods": [{
                "id": "example",
                "name": "Example Mod",
                "enabled": true,
                "files": [{"relative_path": "example.ba2", "kind": "archive"}]
            }]
        }"#;
        std::fs::write(&profile, contents)?;
        let mut app = Sharing::open(&catalog, temp.path())?;
        app.open_profile_import();
        app.profile_path = profile.to_string_lossy().into_owned();

        app.preview_profile();
        finish_task(&mut app);
        assert!(
            app.profile_preview
                .as_ref()
                .is_some_and(profile_import::Proposal::can_apply)
        );
        assert!(
            store::load_or_create_catalog(&catalog)?
                .mod_lists
                .is_empty()
        );

        app.apply_profile();
        let saved = store::load_or_create_catalog(&catalog)?;
        assert_eq!(
            saved.mod_lists["profile-example-profile"].mod_ids,
            ["example"]
        );
        assert_eq!(std::fs::read(&profile)?, contents);
        Ok(())
    }

    /// Delivers a finished background task to the app.
    fn finish(app: &mut Sharing, output: TaskOutput) -> Result<()> {
        let (sender, receiver) = mpsc::channel();
        sender
            .send(Ok(output))
            .ok()
            .context("the receiver is open")?;
        app.task = Some(("Test", receiver));
        app.poll();
        Ok(())
    }

    /// The rollback screen lists the saved catalogs that were loaded.
    #[test]
    fn lists_loaded_saved_catalogs() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut app = Sharing::open(&temp.path().join("admin_catalog.json"), temp.path())?;
        let names = vec!["fallout76_mods_versions-2026-12-01T19-52-00Z.json".to_owned()];

        finish(&mut app, TaskOutput::SavedCatalogs(names.clone()))?;

        assert_eq!(app.saved_catalogs, names);
        assert!(matches!(app.view, View::Rollback));
        Ok(())
    }

    /// The remote view keeps a loaded inventory, also after files were moved to Trash.
    #[test]
    fn keeps_the_loaded_remote_inventory() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut app = Sharing::open(&temp.path().join("admin_catalog.json"), temp.path())?;
        let inventory = |summary: &str| remote::Inventory {
            summary: summary.into(),
            rows: Vec::new(),
            manifest_error: None,
        };

        finish(&mut app, TaskOutput::Remote(inventory("loaded")))?;
        assert_eq!(
            app.remote.as_ref().map(|remote| remote.summary.as_str()),
            Some("loaded")
        );

        finish(&mut app, TaskOutput::Trashed(1, Ok(inventory("reloaded"))))?;
        assert_eq!(
            app.remote.as_ref().map(|remote| remote.summary.as_str()),
            Some("reloaded")
        );
        Ok(())
    }

    /// A mod edited from the upload list keeps its ID.
    #[test]
    fn edits_a_mod_directly_from_the_upload_list() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("admin_catalog.json");
        std::fs::write(temp.path().join("example.ba2"), b"archive")?;
        let mut app = Sharing::open(&path, temp.path())?;
        app.open_picker(PickerMode::Add)?;
        let picker = app.picker.as_mut().context("missing editor")?;
        picker.name = "Example Mod".into();
        picker.files.insert("example.ba2".into());
        app.save();
        finish_task(&mut app);

        let id = app
            .upload_mods()
            .next()
            .context("missing upload mod")?
            .0
            .to_owned();
        app.open_picker(PickerMode::Edit(id.clone()))?;
        let picker = app.picker.as_mut().context("missing editor")?;
        assert_eq!(picker.name, "Example Mod");
        assert_eq!(picker.files, BTreeSet::from(["example.ba2".into()]));
        picker.name = "Updated Mod".into();
        picker.version = "2.0".into();
        app.save();
        finish_task(&mut app);

        let (updated_id, entry) = app.upload_mods().next().context("missing updated mod")?;
        assert_eq!(updated_id, id);
        assert_eq!(entry.name, "Updated Mod");
        assert_eq!(entry.version.as_deref(), Some("2.0"));
        assert!(app.picker.is_none());
        Ok(())
    }

    /// A mod's box switches all its files, and a single file can be turned on in an unshared mod.
    #[test]
    fn toggling_a_mod_controls_its_file_rows() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let catalog = temp.path().join("admin_catalog.json");
        let paths = BTreeSet::from(["alpha.ba2".into(), "settings.ini".into()]);
        std::fs::write(temp.path().join("alpha.ba2"), b"archive")?;
        std::fs::write(temp.path().join("settings.ini"), b"settings")?;
        selection::save_mod(
            &catalog,
            temp.path(),
            selection::ModEdit {
                existing_id: None,
                name: "Mod",
                version: "1.0",
                nexus_url: "",
                nsfw: false,
                files: &paths,
            },
        )?;

        let mut app = Sharing::open(&catalog, temp.path())?;
        app.open_picker(PickerMode::Upload)?;
        let picker = app.picker.as_mut().context("missing upload picker")?;
        picker.expand(0, &app.state);
        assert!(picker.checked(&picker.rows[1]));
        assert!(picker.checked(&picker.rows[2]));

        picker.toggle(0, &app.state);
        assert!(!picker.checked(&picker.rows[1]));
        assert!(!picker.checked(&picker.rows[2]));
        picker.toggle(1, &app.state);
        assert!(picker.mixed(&picker.rows[0]));
        assert!(picker.checked(&picker.rows[1]));
        assert!(!picker.checked(&picker.rows[2]));
        picker.toggle(0, &app.state);
        picker.toggle(0, &app.state);
        assert!(picker.checked(&picker.rows[1]));
        assert!(picker.checked(&picker.rows[2]));
        Ok(())
    }
}
