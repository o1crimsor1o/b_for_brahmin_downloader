#[cfg(feature = "tui")]
use std::time::Duration;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::mpsc,
};

use anyhow::{Context, Result};
#[cfg(feature = "gui")]
use brahmin_core::startup;
use brahmin_core::{
    catalog::{AdminCatalog, CatalogMod},
    presentation::{self, ErrorLog, Herd, Screen, SettingsForm},
    share_settings::ShareAccess,
};
#[cfg(feature = "tui")]
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
#[cfg(feature = "gui")]
use eframe::egui;
#[cfg(feature = "tui")]
use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::Style,
    widgets::{List, ListState, Paragraph, Wrap},
};

use crate::{
    backup, extra, history, nexus_search, presets, profile_import, publish, remote, selection,
    setup, store,
};

const HELP: &[(&str, &str)] = &[
    (
        "Send a mod pack to friends",
        "In Manager, choose Publish Mod Pack to review and publish. In Publisher, open Mod packs to manage releases and find the ready-to-share installers. Players reopen the same installer for updates.",
    ),
    (
        "Set up your Proton Drive folder",
        "In Proton Drive, open sharing for the folder that will hold your downloads. Give anyone with the link Viewer access and copy the whole link, including the part after #.",
    ),
    (
        "Fill in Settings (S in the terminal)",
        "Paste that link into the Proton Drive Viewer link field. Leave Share password blank unless you added a separate password in Proton Drive. Public Drive folder is the path to the same folder in your account, for example /my-files/Fallout76_Public. Choose Apply (Enter). Changes stay in this session.",
    ),
    (
        "Sign in to upload",
        "In a separate terminal, run proton-drive auth login. Then choose Check Proton Drive (C) from the upload list to verify account access and the Viewer link.",
    ),
    (
        "Decide what to publish",
        "Use Add mod (A) to enter the name, version, Nexus Mods URL, and files. In Select upload files (E), expand a mod to select individual files, or turn the parent on or off to apply that choice to every file. Standalone files are shared separately.",
    ),
    (
        "Edit a mod from the upload list",
        "Choose Edit mod next to the mod. In the terminal, highlight it with Up or Down and press I or Enter. Change its name, version, Nexus Mods URL, or files, then choose Save mod. The mod keeps its ID and preset memberships. Use Upload & publish to send the changes live.",
    ),
    (
        "Find a Nexus Mods link",
        "Enter a mod name, then choose Search Nexus Mods (S in the terminal). Choose Use link only or Use Nexus details to fill the name, listed version and URL. In the TUI, press M to switch modes and 1–6 to select. Confirm the version matches your local files before saving.",
    ),
    (
        "Search options",
        "The app searches Nexus Mods directly and shows up to six results without a key. To use a personal Nexus Mods key, set NEXUS_MODS_API_KEY in your private launch environment. Search in browser (W in the terminal) opens DuckDuckGo.",
    ),
    (
        "Import a saved profile",
        "In Manager, export the saved profile for Publisher. In Publisher, choose Mod catalog → Import saved profile (X in the terminal), enter the path to the JSON file Manager saved, and preview. Check the preset order and resolve any missing files or matches. Apply import saves the private catalog. Upload & publish updates the public catalog.",
    ),
    (
        "Manage downloader presets",
        "Open Presets (P) to add a preset, rename it, select its mods, or queue deletion. Mods appear in the order you select them. Review pending changes to undo a preset edit. Deleting a preset removes the group and keeps its mods and files.",
    ),
    (
        "Preview or publish",
        "Save local JSON (G) writes fallout76_mods_versions.json beside the private catalog. Use Upload & publish (U), then Preview presets only (Y) to change the JSON on an existing share. To publish mod files as well, choose Preview files and presets (A). Review the Publish preview and choose Publish these changes (Y). Downloaders can refresh to see the update.",
    ),
    (
        "Update or remove a mod",
        "The public catalog follows your selection. Changed files upload to a new path named by their SHA-256, so the live catalog never points at a half-uploaded file. Unshared mods and deselected files are removed from the catalog when you publish. Their files stay on Drive until you move them to Trash.",
    ),
    (
        "Roll back",
        "Before each publish, the outgoing public catalog is saved to the private archive (BRAHMIN_PRIVATE_DIR, default /my-files/Fallout76_Private_Archive). Choose Roll back (B) to list saved catalogs, preview one, and publish it again. Rolling back needs every file that catalog uses to still be on Drive. The private catalog is not changed.",
    ),
    (
        "Publish B for Brahmin apps",
        "Add or update an app on the command line: brahmin-admin app-set <catalog.json> <app-id> --name <name> --version <version> --linux <build> --windows <build>. It hashes the builds into the private catalog. Then reopen the publisher with that catalog and choose Upload & publish. The preview lists app changes, uploads changed builds to apps/<sha256>/, and keeps the old builds until you move them to Trash. brahmin-admin app-unshare removes an app at the next publish.",
    ),
    (
        "Back up and restore the private catalog",
        "Back up catalog (K in the TUI) uploads the saved private catalog to the private archive (BRAHMIN_PRIVATE_DIR, default /my-files/Fallout76_Private_Archive). It checks that the folder is not shared first. Pending preset changes are not saved yet, so publish or discard them first. Download catalog backup (O) saves a separate admin_catalog.restored-<time>.json file beside the open catalog. Open the publisher with that file to use it.",
    ),
    (
        "Inspect the public share",
        "View remote files (R) pairs files on Drive with the published JSON and flags files missing from either side. Use Move to Trash (Del or D in the TUI) to move the selected remote file to Proton Drive Trash. Move unreferenced files to Trash (T) clears mod and app files the catalog no longer uses. The confirmation explains any effect on the catalog. Use Refresh remote files (R) to recheck the share.",
    ),
];

struct Sharing {
    catalog: PathBuf,
    root: PathBuf,
    state: AdminCatalog,
    picker: Option<Picker>,
    upload_picker: Option<Picker>,
    view: View,
    presets: presets::Editor,
    profile_path: String,
    profile_preview: Option<profile_import::Proposal>,
    #[cfg(feature = "tui")]
    profile_scroll: u16,
    publish_preview: Option<publish::PublishPlan>,
    #[cfg(feature = "tui")]
    publish_scroll: u16,
    remote: Option<remote::Inventory>,
    trash_target: Option<remote::TrashTarget>,
    bulk_trash: Option<Vec<remote::TrashTarget>>,
    saved_catalogs: Vec<String>,
    #[cfg(feature = "tui")]
    saved_selection: ListState,
    #[cfg(feature = "tui")]
    remote_selection: ListState,
    #[cfg(feature = "tui")]
    upload_selection: ListState,
    drive: String,
    access: ShareAccess,
    errors: ErrorLog,
    status: String,
    setup_results: Option<[String; 3]>,
    task: Option<(&'static str, mpsc::Receiver<Result<TaskOutput>>)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Upload,
    Presets,
    ProfileImport,
    PublishPreview,
    Rollback,
    Remote,
}

enum TaskOutput {
    Status(String),
    NexusSearch(nexus_search::Outcome),
    PublishPreview(Box<publish::PublishPlan>),
    SavedCatalogs(Vec<String>),
    Published(AdminCatalog),
    Remote(remote::Inventory),
    /// How many files moved to Trash, and the inventory reloaded afterwards.
    Trashed(usize, Result<remote::Inventory>),
    Setup([setup::Check; 3]),
}

enum Choice {
    Mod { id: String, name: String },
    ModFile { id: String, path: String },
    Standalone,
    File(String),
}

enum PickerMode {
    Upload,
    Add,
    Edit(String),
}

struct Picker {
    rows: Vec<Choice>,
    mods: BTreeMap<String, selection::UploadMod>,
    expanded: BTreeSet<String>,
    standalone_open: bool,
    local: Vec<String>,
    files: BTreeSet<String>,
    cursor: usize,
    mode: PickerMode,
    name: String,
    version: String,
    nexus_url: String,
    nexus_hits: Vec<nexus_search::Hit>,
    #[cfg(feature = "tui")]
    use_nexus_details: bool,
    #[cfg(feature = "tui")]
    field: Option<ModField>,
    status: String,
    #[cfg(feature = "tui")]
    terminal_list: ListState,
}

#[cfg(feature = "tui")]
#[derive(Clone, Copy)]
enum ModField {
    Name,
    Version,
    NexusUrl,
}

impl Choice {
    fn label(&self) -> &str {
        match self {
            Self::Mod { name, .. } => name,
            Self::ModFile { path, .. } | Self::File(path) => path,
            Self::Standalone => "Standalone files",
        }
    }

    #[cfg(feature = "tui")]
    fn mod_id(&self) -> Option<&str> {
        match self {
            Self::Mod { id, .. } | Self::ModFile { id, .. } => Some(id),
            _ => None,
        }
    }
}

impl Picker {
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

    fn is_mod(&self) -> bool {
        !matches!(self.mode, PickerMode::Upload)
    }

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

    fn select_all_files(&mut self) {
        self.files.extend(self.local.iter().cloned());
    }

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

    #[cfg(feature = "tui")]
    fn navigate_tree(&mut self, open: bool, catalog: &AdminCatalog) {
        match self.rows.get(self.cursor) {
            Some(Choice::Mod { id, .. }) if self.expanded.contains(id) != open => {
                self.expand(self.cursor, catalog);
            }
            Some(Choice::Standalone) if self.standalone_open != open => {
                self.expand(self.cursor, catalog);
            }
            Some(Choice::ModFile { id, .. }) if !open => {
                if let Some(parent) = self
                    .rows
                    .iter()
                    .position(|row| matches!(row, Choice::Mod { id: parent, .. } if parent == id))
                {
                    self.expand(parent, catalog);
                }
            }
            Some(Choice::File(_)) if !open => {
                if let Some(parent) = self
                    .rows
                    .iter()
                    .position(|row| matches!(row, Choice::Standalone))
                {
                    self.expand(parent, catalog);
                }
            }
            _ => {}
        }
    }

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
            #[cfg(feature = "tui")]
            profile_scroll: 0,
            publish_preview: None,
            #[cfg(feature = "tui")]
            publish_scroll: 0,
            remote: None,
            trash_target: None,
            bulk_trash: None,
            saved_catalogs: Vec::new(),
            #[cfg(feature = "tui")]
            saved_selection: ListState::default(),
            #[cfg(feature = "tui")]
            remote_selection: ListState::default(),
            #[cfg(feature = "tui")]
            upload_selection: ListState::default(),
            access: ShareAccess::for_interactive_settings(),
            errors: ErrorLog::default(),
            drive: std::env::var("BRAHMIN_DRIVE_ROOT")
                .unwrap_or_else(|_| "/my-files/Fallout76_Public".into())
                .trim()
                .to_owned(),
            status: String::new(),
            setup_results: None,
            task: None,
        })
    }

    fn open_picker(&mut self, mode: PickerMode) -> Result<()> {
        let state = store::load_or_create_catalog(&self.catalog)?;
        let mut mods = BTreeMap::new();
        let mut files = BTreeSet::new();
        let mut name = String::new();
        let mut version = "1.0.0".to_owned();
        let mut nexus_url = String::new();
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
            nexus_hits: Vec::new(),
            #[cfg(feature = "tui")]
            use_nexus_details: false,
            #[cfg(feature = "tui")]
            field: None,
            status,
            #[cfg(feature = "tui")]
            terminal_list: ListState::default(),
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

    fn show_picker(&mut self, mode: PickerMode) {
        if let Err(error) = self.open_picker(mode) {
            self.status = self
                .errors
                .record("Open file selection", &error, &self.access);
        }
    }

    fn cancel_picker(&mut self) {
        self.picker = self.upload_picker.take();
    }

    fn save(&mut self) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        let edited_id = match &picker.mode {
            PickerMode::Edit(id) => Some(id.clone()),
            _ => None,
        };
        let result = if picker.is_mod() {
            let name = if picker.name.trim().is_empty() && edited_id.is_none() {
                picker
                    .files
                    .first()
                    .and_then(|path| Path::new(path).file_stem())
                    .and_then(|name| name.to_str())
                    .unwrap_or_default()
            } else {
                &picker.name
            };
            selection::save_mod(
                &self.catalog,
                &self.root,
                selection::ModEdit {
                    existing_id: edited_id.as_deref(),
                    name,
                    version: &picker.version,
                    nexus_url: &picker.nexus_url,
                    files: &picker.files,
                },
            )
        } else {
            selection::save(&self.catalog, &self.root, &picker.mods, &picker.files)
        };
        match result {
            Ok(state) => {
                self.state = state;
                self.status = if picker.is_mod() {
                    "Saved mod".into()
                } else {
                    "Saved upload selection".into()
                };
                self.cancel_picker();
                if let Some(id) = edited_id
                    && let Some(upload) = &mut self.picker
                {
                    let mut updated = selection::UploadMod::from(&self.state.mods[&id]);
                    updated.shared = upload.mods[&id].shared;
                    upload.mods.insert(id, updated);
                    upload.rebuild(&self.state);
                }
            }
            Err(error) => {
                picker.status =
                    self.errors
                        .record("Save mod or upload selection", &error, &self.access)
            }
        }
    }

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
        #[cfg(feature = "tui")]
        {
            picker.use_nexus_details = false;
        }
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

    fn settings(&self) -> Screen {
        Screen::Settings(SettingsForm::new(
            self.access.clone(),
            self.drive.clone(),
            "Public Drive folder",
            "Use the authenticated Proton Drive path to the same folder, for example /my-files/Fallout76_Public. Sign in with proton-drive auth login before uploading.",
        ).show_viewer_link())
    }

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

    fn upload_mods(&self) -> impl Iterator<Item = (&str, &CatalogMod)> {
        self.state.mods.iter().filter_map(|(id, entry)| {
            (entry.shared && entry.files.values().any(|file| file.upload))
                .then_some((id.as_str(), entry))
        })
    }

    fn upload_apps(&self) -> impl Iterator<Item = &brahmin_core::catalog::CatalogApp> {
        self.state
            .apps
            .values()
            .filter(|app| app.shared && !app.files.is_empty())
    }

    fn has_upload_files(&self) -> bool {
        self.upload_mods().next().is_some()
            || !self.state.extra_files.is_empty()
            || self.upload_apps().next().is_some()
    }

    fn open_profile_import(&mut self) {
        self.profile_preview = None;
        self.status.clear();
        #[cfg(feature = "tui")]
        {
            self.profile_scroll = 0;
        }
        self.view = View::ProfileImport;
    }

    fn preview_profile(&mut self) {
        if self.profile_path.trim().is_empty() {
            self.status = "Enter the path to the profile JSON file saved by Manager.".into();
            return;
        }
        #[cfg(feature = "tui")]
        {
            self.profile_scroll = 0;
        }
        self.profile_preview = match profile_import::Proposal::read(
            &self.catalog,
            Path::new(self.profile_path.trim()),
            &self.root,
        ) {
            Ok(proposal) => {
                self.status = if proposal.can_apply() {
                    "Review the preview, then apply to save to your private catalog.".into()
                } else {
                    "Fix the listed issues, then preview the import again.".into()
                };
                Some(proposal)
            }
            Err(error) => {
                self.status = self
                    .errors
                    .record("Preview profile import", &error, &self.access);
                None
            }
        };
    }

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
                    "Profile imported. Upload & publish to update the public catalog.".into();
            }
            Err(error) => {
                self.status = self
                    .errors
                    .record("Apply profile import", &error, &self.access)
            }
        }
    }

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

    fn apply_inventory(&mut self, mut inventory: remote::Inventory) {
        if let Some(error) = inventory.manifest_error.take() {
            self.errors
                .record("Read remote catalog", &error, &self.access);
        }
        #[cfg(feature = "tui")]
        self.remote_selection
            .select((!inventory.rows.is_empty()).then_some(0));
        self.remote = Some(inventory);
    }

    fn can_publish_presets(&self) -> bool {
        self.presets.pending().is_some() || !self.state.mod_lists.is_empty()
    }

    fn can_publish(&self) -> bool {
        self.can_publish_presets() || self.has_upload_files()
    }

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

    fn cancel_publish_preview(&mut self) {
        self.publish_preview = None;
        self.view = View::Upload;
        self.status = "Publish cancelled. Nothing was written.".into();
    }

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
        self.start(
            "Upload & publish",
            "Uploading the previewed changes and verifying public copies…",
            move || {
                let _lock = draft.as_ref().map(|_| store::lock_catalog(&path)).transpose()?;
                let mut catalog = store::load_or_create_catalog(&path)?;
                if let Some(draft) = &draft {
                    draft.apply(&mut catalog)?;
                }
                anyhow::ensure!(
                    &catalog == plan.catalog(),
                    "The private catalog changed after the preview. Preview again before publishing."
                );
                publisher_runtime()?.block_on(publish::execute(&plan, &access))?;
                if draft.is_some() {
                    store::save_catalog(&path, &catalog)
                        .context("The public catalog was uploaded, but saving the private preset lists failed. Retry to save the draft.")?;
                }
                Ok(TaskOutput::Published(catalog))
            },
        );
    }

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
                #[cfg(feature = "tui")]
                self.saved_selection
                    .select((!names.is_empty()).then_some(0));
                self.saved_catalogs = names;
                self.view = View::Rollback;
                status
            }
            Ok(Ok(TaskOutput::PublishPreview(plan))) => {
                self.publish_preview = Some(*plan);
                #[cfg(feature = "tui")]
                {
                    self.publish_scroll = 0;
                }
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
            Ok(Err(error)) => self.errors.record(operation, &error, &self.access),
            Err(mpsc::TryRecvError::Disconnected) => self.errors.record(
                operation,
                &anyhow::anyhow!("The worker stopped unexpectedly"),
                &self.access,
            ),
            Err(mpsc::TryRecvError::Empty) => return,
        };
        if operation == "Search Nexus Mods"
            && let Some(picker) = &mut self.picker
        {
            picker.status.clone_from(&status);
        }
        self.status = status;
        self.task = None;
    }
}

fn publisher_runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("starting publisher runtime")
}

#[cfg(feature = "tui")]
pub fn tui(catalog: &Path, mods_root: &Path) -> Result<()> {
    let mut app = Sharing::open(catalog, mods_root)?;
    let mut upload_confirmed = false;
    let mut screen = if app.access.link.is_empty() {
        app.settings()
    } else {
        Screen::Main
    };
    let herd = Herd::new();
    ratatui::run(|terminal| -> Result<()> {
        let _paste = presentation::BracketedPaste::enable()?;
        loop {
            app.poll();
            terminal.draw(|frame| draw(frame, &mut app, upload_confirmed, &mut screen, &herd))?;
            if !event::poll(Duration::from_millis(100))? {
                continue;
            }
            let event = event::read()?;
            if matches!(screen, Screen::Main) && app.view == View::PublishPreview {
                if let Event::Key(key) = &event
                    && key.kind == KeyEventKind::Press
                {
                    if matches!(key.code, KeyCode::Char('y' | 'Y')) {
                        if app.task.is_none() {
                            app.publish_previewed();
                        }
                    } else if presentation::document_key(&mut app.publish_scroll, key.code, 'n') {
                        app.cancel_publish_preview();
                    }
                }
                continue;
            }
            if matches!(screen, Screen::Main) && app.view == View::ProfileImport {
                match (&app.profile_preview, &event) {
                    (None, Event::Key(key))
                        if key.kind == KeyEventKind::Press && key.code == KeyCode::Esc =>
                    {
                        app.view = View::Upload;
                    }
                    (None, Event::Key(key))
                        if key.kind == KeyEventKind::Press && key.code == KeyCode::Enter =>
                    {
                        app.preview_profile();
                    }
                    (None, _) => presentation::edit_text(&mut app.profile_path, event),
                    (Some(preview), Event::Key(key)) if key.kind == KeyEventKind::Press => {
                        if key.code == KeyCode::Enter && preview.can_apply() {
                            app.apply_profile();
                        } else if presentation::document_key(&mut app.profile_scroll, key.code, 'e')
                        {
                            app.profile_preview = None;
                            app.profile_scroll = 0;
                            app.status.clear();
                        }
                    }
                    _ => {}
                }
                continue;
            }
            if let Event::Key(key) = &event
                && matches!(key.code, KeyCode::PageUp | KeyCode::PageDown)
            {
                app.errors.scroll(key.code == KeyCode::PageDown);
                continue;
            }
            if let Screen::Settings(form) = &mut screen {
                if matches!(&event, Event::Key(key) if key.code == KeyCode::Esc)
                    || (form.input(event) && app.apply_settings(form))
                {
                    screen = Screen::Main;
                }
                continue;
            }
            if matches!(screen, Screen::Main) && app.view == View::Presets {
                match app.presets.input(event, &app.state) {
                    Ok(true) => app.view = View::Upload,
                    Ok(false) => {}
                    Err(error) => {
                        app.status = app.errors.record("Edit preset", &error, &app.access)
                    }
                }
                continue;
            }
            if let Some(picker) = &mut app.picker
                && let Some(field) = picker.field
            {
                if matches!(&event, Event::Key(key) if matches!(key.code, KeyCode::Esc | KeyCode::Enter))
                {
                    picker.field = None;
                } else {
                    let target = match field {
                        ModField::Name => &mut picker.name,
                        ModField::Version => &mut picker.version,
                        ModField::NexusUrl => &mut picker.nexus_url,
                    };
                    presentation::edit_text(target, event);
                }
                continue;
            }
            let Event::Key(key) = event else {
                continue;
            };
            if key.kind != KeyEventKind::Press || app.task.is_some() {
                continue;
            }
            if let Screen::Help(scroll) = &mut screen {
                if presentation::document_key(scroll, key.code, 'h') {
                    screen = Screen::Main;
                }
            } else if matches!(screen, Screen::Errors) {
                match key.code {
                    KeyCode::Up => app.errors.scroll(false),
                    KeyCode::Down => app.errors.scroll(true),
                    KeyCode::Esc | KeyCode::Char('l' | 'L') => screen = Screen::Main,
                    _ => {}
                }
            } else if let Screen::About(scroll) = &mut screen {
                if presentation::document_key(scroll, key.code, 'v') {
                    screen = Screen::Main;
                }
            } else if app.view == View::Rollback {
                let count = app.saved_catalogs.len();
                let index = app.saved_selection.selected().unwrap_or(0);
                match key.code {
                    KeyCode::Esc => app.view = View::Upload,
                    KeyCode::Up if count > 0 => {
                        app.saved_selection.select(Some(index.saturating_sub(1)))
                    }
                    KeyCode::Down if count > 0 => {
                        app.saved_selection.select(Some((index + 1).min(count - 1)))
                    }
                    KeyCode::Enter => {
                        if let Some(name) = app.saved_catalogs.get(index).cloned() {
                            app.preview_rollback(name);
                        }
                    }
                    KeyCode::Char('l' | 'L') => screen = Screen::Errors,
                    _ => {}
                }
            } else if app.view == View::Remote {
                if app.bulk_trash.is_some() {
                    match key.code {
                        KeyCode::Char('y' | 'Y') => app.trash_unreferenced(),
                        KeyCode::Esc | KeyCode::Char('n' | 'N') => app.bulk_trash = None,
                        _ => {}
                    }
                    continue;
                }
                if app.trash_target.is_some() {
                    match key.code {
                        KeyCode::Char('y' | 'Y') => app.trash_remote(),
                        KeyCode::Esc | KeyCode::Char('n' | 'N') => app.trash_target = None,
                        _ => {}
                    }
                    continue;
                }
                let count = app
                    .remote
                    .as_ref()
                    .map_or(0, |inventory| inventory.rows.len());
                let index = app.remote_selection.selected().unwrap_or(0);
                match key.code {
                    KeyCode::Esc => app.view = View::Upload,
                    KeyCode::Char('r' | 'R') => app.show_remote(&mut screen),
                    KeyCode::Up if count > 0 => {
                        app.remote_selection.select(Some(index.saturating_sub(1)))
                    }
                    KeyCode::Down if count > 0 => app
                        .remote_selection
                        .select(Some((index + 1).min(count - 1))),
                    KeyCode::Char('t' | 'T') => app.request_bulk_trash(),
                    KeyCode::Delete | KeyCode::Char('d' | 'D') => {
                        app.trash_target = app
                            .remote
                            .as_ref()
                            .and_then(|inventory| inventory.rows.get(index))
                            .and_then(|row| row.target.clone());
                    }
                    KeyCode::Char('l' | 'L') => screen = Screen::Errors,
                    _ => {}
                }
            } else if let Some(picker) = &mut app.picker {
                if !picker.nexus_hits.is_empty() {
                    match key.code {
                        KeyCode::Esc => picker.nexus_hits.clear(),
                        KeyCode::Char('m' | 'M') => {
                            picker.use_nexus_details = !picker.use_nexus_details
                        }
                        KeyCode::Char(number @ '1'..='6') => {
                            picker.use_nexus_result(
                                (number as u8 - b'1') as usize,
                                picker.use_nexus_details,
                            );
                        }
                        _ => {}
                    }
                    continue;
                }
                match key.code {
                    KeyCode::Esc => app.cancel_picker(),
                    KeyCode::Char('a' | 'A') => app.save(),
                    KeyCode::Char('l' | 'L') => screen = Screen::Errors,
                    KeyCode::Char('t' | 'T') if picker.is_mod() => picker.select_all_files(),
                    KeyCode::Char('d' | 'D') if picker.is_mod() => picker.files.clear(),
                    KeyCode::Char('n' | 'N') if picker.is_mod() => {
                        picker.field = Some(ModField::Name)
                    }
                    KeyCode::Char('m' | 'M') if picker.is_mod() => {
                        picker.field = Some(ModField::Version)
                    }
                    KeyCode::Char('s' | 'S') if picker.is_mod() => app.search_nexus(false),
                    KeyCode::Char('w' | 'W') if picker.is_mod() => app.search_nexus(true),
                    KeyCode::Char('k' | 'K') if picker.is_mod() => {
                        picker.field = Some(ModField::NexusUrl)
                    }
                    KeyCode::Char('i' | 'I') if !picker.is_mod() => {
                        if let Some(id) = picker
                            .rows
                            .get(picker.cursor)
                            .and_then(Choice::mod_id)
                            .map(str::to_owned)
                        {
                            app.show_picker(PickerMode::Edit(id));
                        }
                    }
                    KeyCode::Left | KeyCode::Right if !picker.is_mod() => {
                        picker.navigate_tree(key.code == KeyCode::Right, &app.state)
                    }
                    KeyCode::Up => picker.cursor = picker.cursor.saturating_sub(1),
                    KeyCode::Down => {
                        picker.cursor = (picker.cursor + 1).min(picker.rows.len().saturating_sub(1))
                    }
                    KeyCode::Enter | KeyCode::Char(' ' | 's' | 'S') => {
                        picker.toggle(picker.cursor, &app.state)
                    }
                    _ => {}
                }
            } else if upload_confirmed {
                upload_confirmed = false;
                let can_publish_presets = app.can_publish_presets();
                match key.code {
                    KeyCode::Char('y' | 'Y') => app.preview_upload(!can_publish_presets),
                    KeyCode::Char('a' | 'A') if can_publish_presets && app.has_upload_files() => {
                        app.preview_upload(true)
                    }
                    _ => {}
                }
            } else {
                match key.code {
                    KeyCode::Char('q' | 'Q') | KeyCode::Esc => return Ok(()),
                    KeyCode::Char('v' | 'V') => screen = Screen::About(0),
                    KeyCode::Char('s' | 'S') => screen = app.settings(),
                    KeyCode::Char('l' | 'L') => screen = Screen::Errors,
                    KeyCode::Char('h' | 'H') => screen = Screen::Help(0),
                    KeyCode::Up | KeyCode::Down => {
                        let count = app.upload_mods().count()
                            + app.state.extra_files.len()
                            + app.upload_apps().count();
                        if count > 0 {
                            let current = app.upload_selection.selected().unwrap_or(0);
                            let next = if key.code == KeyCode::Up {
                                current.saturating_sub(1)
                            } else {
                                (current + 1).min(count - 1)
                            };
                            app.upload_selection.select(Some(next));
                        }
                    }
                    KeyCode::Enter | KeyCode::Char('i' | 'I') => {
                        let id = app
                            .upload_selection
                            .selected()
                            .and_then(|index| app.upload_mods().nth(index))
                            .map(|(id, _)| id.to_owned());
                        if let Some(id) = id {
                            app.show_picker(PickerMode::Edit(id));
                        }
                    }
                    KeyCode::Char('e' | 'E') => app.show_picker(PickerMode::Upload),
                    KeyCode::Char('a' | 'A') => app.show_picker(PickerMode::Add),
                    KeyCode::Char('g' | 'G') => app.generate(),
                    KeyCode::Char('c' | 'C') => app.check_setup(),
                    KeyCode::Char('p' | 'P') => app.open_presets(),
                    KeyCode::Char('x' | 'X') => app.open_profile_import(),
                    KeyCode::Char('r' | 'R') => app.show_remote(&mut screen),
                    KeyCode::Char('b' | 'B') => app.open_rollback(&mut screen),
                    KeyCode::Char('k' | 'K') => app.backup_catalog(),
                    KeyCode::Char('o' | 'O') => app.restore_catalog(),
                    KeyCode::Char('u' | 'U') if app.can_publish() => {
                        upload_confirmed = app.prepare_upload(&mut screen);
                    }
                    _ => {}
                }
            }
        }
    })
}

fn moved_files(count: usize) -> String {
    if count == 1 {
        "File".into()
    } else {
        format!("{count} files")
    }
}

#[cfg(feature = "tui")]
fn draw(frame: &mut Frame<'_>, app: &mut Sharing, confirm: bool, screen: &mut Screen, herd: &Herd) {
    presentation::tui_background(frame);
    let accent = brahmin_core::presentation::tui_color(brahmin_core::palette::ACCENT);
    let expanded_errors = matches!(screen, Screen::Errors);
    let [banner, list, footer, errors, status_bar] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(1),
        Constraint::Length(5),
        Constraint::Length(if expanded_errors {
            0
        } else if matches!(screen, Screen::Settings(_)) {
            4
        } else {
            (frame.area().height / 5).clamp(4, 8)
        }),
        Constraint::Length(presentation::tui_status_height(
            frame.area().width,
            frame.area().height,
        )),
    ])
    .areas(frame.area());
    frame.render_widget(
        Paragraph::new(presentation::tui_brand(
            "B for Brahmin • Publisher",
            banner.width,
        ))
        .style(Style::new().fg(accent)),
        banner,
    );
    let status = app
        .picker
        .as_ref()
        .map_or(app.status.as_str(), |picker| &picker.status);
    let status = if status.is_empty() { "Ready" } else { status };
    frame.render_widget(
        presentation::tui_status(herd, status, status_bar.width, status_bar.height),
        status_bar,
    );
    if !expanded_errors {
        frame.render_widget(
            app.errors.tui_panel(errors, "Error log · PgUp/PgDn"),
            errors,
        );
    }
    let back = match screen {
        Screen::Settings(form) => {
            frame.render_widget(form.tui(), list);
            presentation::SETTINGS_KEYS
        }
        Screen::Errors => {
            frame.render_widget(app.errors.tui(list), list);
            "↑↓ Scroll    L / Esc Back"
        }
        Screen::Help(scroll) => {
            frame.render_widget(presentation::tui_help(HELP, list, scroll), list);
            "↑↓ Scroll    H / Esc Back"
        }
        Screen::About(scroll) => {
            frame.render_widget(
                presentation::tui_about(&app.about_details(), list, scroll),
                list,
            );
            "↑↓ Scroll    V / Esc Back"
        }
        Screen::Main => "",
    };
    if !back.is_empty() {
        frame.render_widget(Paragraph::new(back).wrap(Wrap { trim: true }), footer);
        return;
    }
    let controls = match app.view {
        View::ProfileImport => {
            let (text, controls) = if let Some(preview) = &app.profile_preview {
                (
                    preview
                        .lines
                        .iter()
                        .map(|line| presentation::terminal_text(line))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    if preview.can_apply() {
                        "↑↓ / PgUp PgDn Scroll    Enter Apply import    Esc Edit path"
                    } else {
                        "↑↓ / PgUp PgDn Scroll    Esc Edit path"
                    },
                )
            } else {
                (
                    format!(
                        "Enter the path to the JSON file saved by Manager (b_for_brahmin_export.json).\nMods directory: {}\n\nFile path: {}",
                        presentation::terminal_text(&app.root.display().to_string()),
                        presentation::terminal_text(&app.profile_path)
                    ),
                    "Enter Preview import    Ctrl+U Clear path    Esc Back",
                )
            };
            frame.render_widget(
                Paragraph::new(text)
                    .block(brahmin_core::presentation::tui_box().title("Import profile"))
                    .wrap(Wrap { trim: false })
                    .scroll((app.profile_scroll, 0)),
                list,
            );
            Some(controls)
        }
        View::PublishPreview => {
            let text = app
                .publish_preview
                .as_ref()
                .map_or_else(String::new, |plan| {
                    plan.lines
                        .iter()
                        .map(|line| presentation::terminal_text(line))
                        .collect::<Vec<_>>()
                        .join("\n")
                });
            frame.render_widget(
                Paragraph::new(text)
                    .block(brahmin_core::presentation::tui_box().title("Publish preview"))
                    .wrap(Wrap { trim: false })
                    .scroll((app.publish_scroll, 0)),
                list,
            );
            Some("↑↓ / PgUp PgDn Scroll    Y Publish these changes    N / Esc Cancel")
        }
        View::Presets => Some(app.presets.draw(frame, list, &app.state, accent)),
        View::Rollback => {
            if app.saved_catalogs.is_empty() {
                frame.render_widget(
                    Paragraph::new("No saved catalogs. One is saved to the private archive before each publish.")
                        .block(brahmin_core::presentation::tui_box().title("Roll back the public catalog"))
                        .wrap(Wrap { trim: true }),
                    list,
                );
            } else {
                let items = app
                    .saved_catalogs
                    .iter()
                    .map(|name| presentation::terminal_text(name));
                frame.render_stateful_widget(
                    List::new(items)
                        .block(
                            brahmin_core::presentation::tui_box()
                                .title("Saved public catalogs · newest first"),
                        )
                        .highlight_style(brahmin_core::presentation::tui_selected()),
                    list,
                    &mut app.saved_selection,
                );
            }
            Some("↑↓ Select    Enter Preview rollback    L Error log    Esc Back")
        }
        View::Remote => {
            if let Some(targets) = &app.bulk_trash {
                let mut text = format!(
                    "Move {} files that the published catalog no longer uses to Proton Drive Trash?\nSaved catalogs that use them can no longer be rolled back to until you restore them from Trash.\n",
                    targets.len()
                );
                for target in targets {
                    text.push('\n');
                    text.push_str(&presentation::terminal_text(&target.label));
                }
                frame.render_widget(
                    Paragraph::new(text)
                        .block(
                            brahmin_core::presentation::tui_box()
                                .title("Confirm moving unreferenced files"),
                        )
                        .wrap(Wrap { trim: false }),
                    list,
                );
                Some("Y Move all to Trash    N / Esc Cancel")
            } else if let Some(target) = &app.trash_target {
                let text = format!(
                    "Move this remote file to Proton Drive Trash?\n{}\n{}",
                    presentation::terminal_text(&target.label),
                    target.impact
                );
                frame.render_widget(
                    Paragraph::new(text)
                        .block(
                            brahmin_core::presentation::tui_box()
                                .title("Confirm moving file to Trash"),
                        )
                        .wrap(Wrap { trim: false }),
                    list,
                );
                Some("Y Move to Trash    N / Esc Cancel")
            } else {
                if let Some(inventory) = &app.remote {
                    inventory.tui(frame, list, &mut app.remote_selection);
                } else {
                    frame.render_widget(
                        Paragraph::new("Remote inventory has not loaded.").block(
                            brahmin_core::presentation::tui_box().title("View remote files"),
                        ),
                        list,
                    );
                }
                Some(
                    "↑↓ Select file    Del / D Trash file    T Trash unreferenced    R Refresh remote files    L Error log    Esc Back",
                )
            }
        }
        View::Upload => None,
    };
    if let Some(controls) = controls {
        frame.render_widget(Paragraph::new(controls).wrap(Wrap { trim: true }), footer);
        return;
    }
    if let Some(picker) = &mut app.picker {
        if !picker.nexus_hits.is_empty() {
            let hits = picker.nexus_hits.iter().enumerate().map(|(index, hit)| {
                let id = hit.url.rsplit('/').next().unwrap_or_default();
                format!(
                    "{}  {}  ·  {}  ·  #{id}",
                    index + 1,
                    presentation::terminal_text(&hit.title),
                    presentation::terminal_text(
                        hit.version.as_deref().unwrap_or("Version unavailable")
                    )
                )
            });
            frame.render_widget(
                List::new(hits).block(
                    brahmin_core::presentation::tui_box().title("Fallout 76 Nexus Mods results"),
                ),
                list,
            );
            frame.render_widget(
                Paragraph::new(if picker.use_nexus_details {
                    "1–6 Use name, version and link    M Link only    Esc Back"
                } else {
                    "1–6 Use link only    M Include name and version    Esc Back"
                }),
                footer,
            );
            return;
        }
        let list = if picker.is_mod() {
            let [fields, list] =
                Layout::vertical([Constraint::Length(6), Constraint::Min(1)]).areas(list);
            let [top, nexus] =
                Layout::vertical([Constraint::Length(3), Constraint::Length(3)]).areas(fields);
            let [name, version] =
                Layout::horizontal([Constraint::Percentage(65), Constraint::Percentage(35)])
                    .areas(top);
            let name_value = if matches!(picker.mode, PickerMode::Add)
                && picker.name.is_empty()
                && !matches!(picker.field, Some(ModField::Name))
            {
                "(uses first selected filename)"
            } else {
                &picker.name
            };
            for (area, title, value, active) in [
                (
                    name,
                    "Mod name · N",
                    name_value,
                    matches!(picker.field, Some(ModField::Name)),
                ),
                (
                    version,
                    "Version · M",
                    &picker.version,
                    matches!(picker.field, Some(ModField::Version)),
                ),
                (
                    nexus,
                    "Nexus Mods URL · K",
                    &picker.nexus_url,
                    matches!(picker.field, Some(ModField::NexusUrl)),
                ),
            ] {
                let value = presentation::terminal_text(value);
                let block = brahmin_core::presentation::tui_box().title(title);
                let style = if active {
                    Style::new().fg(accent)
                } else {
                    Style::default()
                };
                let inner = block.inner(area);
                let width = ratatui::text::Line::raw(value.as_str()).width();
                let width = u16::try_from(width).unwrap_or(u16::MAX);
                let scroll = if active {
                    width.saturating_sub(inner.width.saturating_sub(1))
                } else {
                    0
                };
                frame.render_widget(
                    Paragraph::new(value)
                        .block(block.border_style(style))
                        .scroll((0, scroll)),
                    area,
                );
                if active && inner.width > 0 && inner.height > 0 {
                    frame.set_cursor_position((
                        inner.x + width.saturating_sub(scroll).min(inner.width - 1),
                        inner.y,
                    ));
                }
            }
            list
        } else {
            list
        };
        picker
            .terminal_list
            .select((!picker.rows.is_empty()).then_some(picker.cursor));
        let rows: Vec<_> = picker
            .rows
            .iter()
            .map(|row| {
                let mark = if picker.mixed(row) {
                    "-"
                } else if picker.checked(row) {
                    "x"
                } else {
                    " "
                };
                let label = presentation::terminal_text(row.label());
                match row {
                    Choice::Mod { id, .. } => {
                        let arrow = if picker.expanded.contains(id) {
                            "▾"
                        } else {
                            "▸"
                        };
                        let files = &picker.mods[id];
                        let selected = if files.shared {
                            files.files.values().filter(|enabled| **enabled).count()
                        } else {
                            0
                        };
                        format!(
                            "{arrow} [{mark}] {label} · {selected}/{} files",
                            files.files.len()
                        )
                    }
                    Choice::Standalone => {
                        format!("{} {label}", if picker.standalone_open { "▾" } else { "▸" })
                    }
                    Choice::ModFile { .. } => format!("    [{mark}] {label}"),
                    Choice::File(_) => format!("  [{mark}] {label}"),
                }
            })
            .collect();
        frame.render_stateful_widget(
            List::new(rows)
                .highlight_style(brahmin_core::presentation::tui_selected())
                .block(
                    brahmin_core::presentation::tui_box().title(if picker.is_mod() {
                        format!(
                            "Mod files · {} of {} selected",
                            picker.files.len(),
                            picker.rows.len()
                        )
                    } else {
                        "Select mods and files".to_owned()
                    }),
                ),
            list,
            &mut picker.terminal_list,
        );
        let controls = if picker.field.is_some() {
            "Type or paste    Ctrl+U Clear    Enter / Esc Finish editing".to_owned()
        } else if picker.is_mod() {
            "N Name    M Version    K Nexus Mods URL    S Search Nexus Mods\nW Search in browser    T Select all    D Deselect all\nSpace Toggle file    A Save mod    Esc Cancel".to_owned()
        } else {
            format!(
                "{}\n← Collapse / → Expand    Enter / Space Toggle    I Edit mod\nA Save selection    Esc Cancel",
                presentation::terminal_text(&app.root.display().to_string())
            )
        };
        frame.render_widget(Paragraph::new(controls).wrap(Wrap { trim: true }), footer);
        return;
    }
    let list = if let Some(results) = &app.setup_results {
        let [checks, list] =
            Layout::vertical([Constraint::Length(5), Constraint::Min(1)]).areas(list);
        frame.render_widget(
            Paragraph::new(results.join("\n"))
                .block(brahmin_core::presentation::tui_box().title("Proton Drive setup")),
            checks,
        );
        list
    } else {
        list
    };
    let pending = app
        .presets
        .pending()
        .map_or(0, |draft| draft.changes().len());
    let block = brahmin_core::presentation::tui_box()
        .title(format!("Upload list · {pending} pending preset changes"));
    if !app.has_upload_files() {
        frame.render_widget(
            Paragraph::new("Press E to select upload files or A to add a mod.")
                .block(block)
                .wrap(Wrap { trim: true }),
            list,
        );
    } else {
        let mut rows: Vec<_> = app
            .upload_mods()
            .map(|(_, entry)| {
                let count = entry.files.values().filter(|file| file.upload).count();
                format!(
                    "{} · {count} selected files",
                    presentation::terminal_text(&entry.name)
                )
            })
            .collect();
        rows.extend(
            app.state
                .extra_files
                .keys()
                .map(|name| format!("extra/{}", presentation::terminal_text(name))),
        );
        rows.extend(app.upload_apps().map(|entry| {
            format!(
                "{} · {} app builds",
                presentation::terminal_text(&entry.name),
                entry.files.len()
            )
        }));
        let index = app
            .upload_selection
            .selected()
            .unwrap_or(0)
            .min(rows.len() - 1);
        app.upload_selection.select(Some(index));
        frame.render_stateful_widget(
            List::new(rows)
                .block(block)
                .highlight_style(brahmin_core::presentation::tui_selected()),
            list,
            &mut app.upload_selection,
        );
    }
    let keys = if confirm && app.can_publish_presets() {
        if app.has_upload_files() {
            "Y Preview presets only    A Preview files and presets    Esc Cancel"
        } else {
            "Y Preview presets only    Esc Cancel"
        }
    } else if confirm {
        "Y Preview files and catalog    Any other key Cancel"
    } else {
        "X Import profile    P Presets    A Add mod    E Select files    I / Enter Edit mod\nU Upload & publish    G Save local JSON    R View remote files    B Roll back\nC Check Drive    K Back up catalog    O Download catalog backup\nS Settings    H Help    L Error log    V About    Q Quit"
    };
    frame.render_widget(
        Paragraph::new(format!(
            "{}\n{keys}",
            presentation::terminal_text(&app.drive)
        ))
        .wrap(Wrap { trim: true }),
        footer,
    );
}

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

#[cfg(feature = "gui")]
struct Desktop {
    app: Sharing,
    confirm: bool,
    pack_releases: crate::pack_release_gui::PackReleases,
    show_packs: bool,
    screen: Screen,
    herd: Herd,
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
                        ("Publisher help", Screen::Help(0)),
                        ("Error log", Screen::Errors),
                        ("About", Screen::About(0)),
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
            Screen::Help(_) => {
                presentation::gui_help(ui, HELP);
                return;
            }
            Screen::About(_) => {
                presentation::gui_about(ui, &app.about_details());
                return;
            }
            Screen::Main => {}
        }
        if *show_packs {
            pack_releases.show(ui, &app.access);
            return;
        }
        match app.view {
            View::ProfileImport => {
                presentation::gui_heading(ui, "Import a saved profile");
                ui.label("Import a saved Manager profile into the private mod catalog.");
                ui.label(format!("Mods directory: {}", app.root.display()));
                let label = ui.label("Manager JSON file");
                if ui
                    .add(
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
                    if ui.button("Browse…").clicked() {
                        if let Some(path) = rfd::FileDialog::new()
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
                    }
                    if ui
                        .add_enabled(
                            !app.profile_path.trim().is_empty(),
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

    #[cfg(feature = "tui")]
    #[test]
    fn renders_upload_list_with_only_an_app_build() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let catalog = temp.path().join("admin_catalog.json");
        let build = temp.path().join("example-app");
        std::fs::write(&build, b"example build")?;
        crate::apps::set(
            &catalog,
            "example",
            crate::apps::AppChange {
                name: Some("Example App".into()),
                version: Some("1.0".into()),
                files: vec![(brahmin_core::manifest::Platform::Linux, build)],
                ..Default::default()
            },
        )?;
        let mut app = Sharing::open(&catalog, temp.path())?;
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30))?;

        terminal.draw(|frame| draw(frame, &mut app, false, &mut Screen::Main, &Herd::new()))?;

        assert_eq!(app.upload_selection.selected(), Some(0));
        Ok(())
    }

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

        let (updated_id, entry) = app.upload_mods().next().context("missing updated mod")?;
        assert_eq!(updated_id, id);
        assert_eq!(entry.name, "Updated Mod");
        assert_eq!(entry.version.as_deref(), Some("2.0"));
        assert!(app.picker.is_none());
        Ok(())
    }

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
