#[cfg(feature = "tui")]
use std::time::Duration;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::mpsc,
};

use anyhow::{Context, Result};
use brahmin_core::{
    catalog::AdminCatalog,
    presentation::{self, ErrorLog, Herd, Screen, SettingsForm},
    share_settings::ShareAccess,
    startup,
};
#[cfg(feature = "tui")]
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
#[cfg(feature = "gui")]
use eframe::egui;
#[cfg(feature = "tui")]
use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Style},
    widgets::{Block, List, ListState, Paragraph, Wrap},
};

use crate::{extra, presets, publish, remote, selection, setup, store};

const HELP: &[(&str, &str)] = &[
    (
        "Set up your Proton Drive folder",
        "In Proton Drive, open sharing for the folder that will hold your downloads. Give anyone with the link Viewer access and copy the whole link, including the part after #.",
    ),
    (
        "Fill in Settings (S in the terminal)",
        "Paste that link into Proton Drive Viewer link. Leave Share password blank unless you added a separate password in Proton Drive. Public Drive folder is the path to the same folder in your account, for example /my-files/Fallout76_Public. Choose Apply (Enter). Changes stay in this session.",
    ),
    (
        "Sign in to upload",
        "In a separate terminal, run proton-drive auth login. Then choose Check Proton Drive (C) from the upload list to verify account access and the Viewer link.",
    ),
    (
        "Decide what to publish",
        "Select files or mods (E) adds imported mods and standalone files to the upload list. Standalone files are shared separately. To make a downloadable mod, choose New mod bundle (B), fill in its name and version, and select its files. Use Select all or Deselect all (T or D in the terminal) to update the whole file list.",
    ),
    (
        "Manage downloader presets",
        "Open Presets (P) to add a preset, rename it, select its mods, or queue deletion. Mods appear in the order you select them. Review pending changes to undo a preset edit. Deleting a preset removes the group and keeps its mods and files.",
    ),
    (
        "Preview or publish",
        "Generate JSON (G) previews the draft. Use Upload & publish (U), then Publish presets only (Y) to change the JSON on an existing share. To publish new mods as well, choose Publish presets and selected files (A). Downloaders can refresh to see the update.",
    ),
    (
        "Inspect the public share",
        "Show remote (R) pairs files on Drive with the published JSON and flags files missing from either side. Use Delete (Del or D in the TUI) to move the selected remote file to Proton Drive Trash. The confirmation explains any effect on the catalog. Use Refresh remote (R) to recheck the share.",
    ),
];

struct Sharing {
    catalog: PathBuf,
    root: PathBuf,
    state: AdminCatalog,
    picker: Option<Picker>,
    view: View,
    presets: presets::Editor,
    remote: Option<remote::Inventory>,
    trash_target: Option<remote::TrashTarget>,
    #[cfg(feature = "tui")]
    remote_selection: ListState,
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
    Remote,
}

enum TaskOutput {
    Status(String),
    Published(AdminCatalog),
    Remote(remote::Inventory),
    Trashed(Result<remote::Inventory>),
    Setup([setup::Check; 3]),
}

enum Choice {
    Mod { id: String, name: String },
    File(String),
}

struct Picker {
    rows: Vec<Choice>,
    mods: BTreeMap<String, bool>,
    files: BTreeSet<String>,
    cursor: usize,
    bundle: bool,
    name: String,
    version: String,
    #[cfg(feature = "tui")]
    bundle_field: Option<BundleField>,
    status: String,
    #[cfg(feature = "tui")]
    terminal_list: ListState,
}

#[cfg(feature = "tui")]
#[derive(Clone, Copy)]
enum BundleField {
    Name,
    Version,
}

impl Choice {
    fn label(&self) -> &str {
        match self {
            Self::Mod { name, .. } => name,
            Self::File(name) => name,
        }
    }
}

impl Picker {
    fn checked(&self, choice: &Choice) -> bool {
        match choice {
            Choice::Mod { id, .. } => self.mods[id],
            Choice::File(path) => self.files.contains(path),
        }
    }

    fn select_all_files(&mut self) {
        self.files
            .extend(self.rows.iter().filter_map(|row| match row {
                Choice::File(path) => Some(path.clone()),
                Choice::Mod { .. } => None,
            }));
    }

    fn toggle(&mut self, index: usize) {
        if let Some(choice) = self.rows.get(index) {
            self.cursor = index;
            match choice {
                Choice::Mod { id, .. } => {
                    if let Some(value) = self.mods.get_mut(id) {
                        *value = !*value;
                    }
                }
                Choice::File(path) => {
                    if !self.files.remove(path) {
                        self.files.insert(path.clone());
                    }
                }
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
            view: View::Upload,
            presets: presets::Editor::default(),
            remote: None,
            trash_target: None,
            #[cfg(feature = "tui")]
            remote_selection: ListState::default(),
            access: ShareAccess::from_env(),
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

    fn open_picker(&mut self, bundle: bool) -> Result<()> {
        self.state = store::load_or_create_catalog(&self.catalog)?;
        let mut mods = BTreeMap::new();
        let mut rows = Vec::new();
        let mut files = BTreeSet::new();
        if !bundle {
            mods.extend(
                self.state
                    .mods
                    .iter()
                    .map(|(id, entry)| (id.clone(), entry.shared)),
            );
            rows.extend(self.state.mods.iter().map(|(id, entry)| Choice::Mod {
                id: id.clone(),
                name: entry.name.clone(),
            }));
            files = extra::selected_sources(&self.state);
        }
        let (mut local, status) = match extra::browse(&self.root) {
            Ok(paths) => (paths, String::new()),
            Err(error) => (
                Vec::new(),
                self.errors
                    .record("Browse mods directory", &error, &self.access),
            ),
        };
        if bundle && let Ok(root) = self.root.canonicalize() {
            for path in [&self.catalog, &store::catalog_lock_path(&self.catalog)] {
                if let Ok(path) = path.canonicalize()
                    && let Ok(relative) = path.strip_prefix(&root)
                {
                    local.retain(|file| Path::new(file) != relative);
                }
            }
        }
        local.extend(files.iter().cloned());
        local.sort();
        local.dedup();
        rows.extend(local.into_iter().map(Choice::File));
        self.picker = Some(Picker {
            rows,
            mods,
            files,
            cursor: 0,
            bundle,
            name: String::new(),
            version: "1.0.0".into(),
            #[cfg(feature = "tui")]
            bundle_field: None,
            status,
            #[cfg(feature = "tui")]
            terminal_list: ListState::default(),
        });
        Ok(())
    }

    fn show_picker(&mut self, bundle: bool) {
        if let Err(error) = self.open_picker(bundle) {
            self.status = self
                .errors
                .record("Open file selection", &error, &self.access);
        }
    }

    fn save(&mut self) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        let result = if picker.bundle {
            let name = if picker.name.trim().is_empty() {
                picker
                    .files
                    .first()
                    .and_then(|path| Path::new(path).file_stem())
                    .and_then(|name| name.to_str())
                    .unwrap_or_default()
            } else {
                &picker.name
            };
            selection::add_bundle(
                &self.catalog,
                &self.root,
                &picker.files,
                name,
                &picker.version,
            )
        } else {
            selection::save(&self.catalog, &self.root, &picker.mods, &picker.files)
        };
        match result {
            Ok(state) => {
                self.state = state;
                self.status = "Saved upload selection".into();
                self.picker = None;
            }
            Err(error) => {
                picker.status = self
                    .errors
                    .record("Save upload selection", &error, &self.access)
            }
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
            ("Upload list entries", self.rows().count().to_string()),
        ]
    }

    fn rows(&self) -> impl Iterator<Item = String> + '_ {
        let mods = self
            .state
            .mods
            .values()
            .filter(|entry| entry.shared)
            .flat_map(|entry| {
                entry
                    .files
                    .iter()
                    .filter(|(_, file)| file.upload)
                    .map(move |(name, _)| format!("{}  ·  mods/{name}", entry.name))
            });
        mods.chain(
            self.state
                .extra_files
                .keys()
                .map(|name| format!("extra/{name}")),
        )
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
            self.status = self.errors.record("Show remote", &error, &self.access);
            *screen = self.settings();
            return;
        }
        self.view = View::Remote;
        self.trash_target = None;
        let access = self.access.clone();
        self.start(
            "Show remote",
            "Reading the public Drive folder and catalog…",
            move || {
                let inventory = publisher_runtime()?.block_on(remote::inspect(&access))?;
                Ok(TaskOutput::Remote(inventory))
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
            "Delete remote file",
            "Moving the file to Proton Drive Trash…",
            move || {
                let runtime = publisher_runtime()?;
                runtime.block_on(target.trash(&root, &access))?;
                Ok(TaskOutput::Trashed(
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

    fn can_publish(&self) -> bool {
        self.presets.pending().is_some() || self.rows().next().is_some()
    }

    fn generate(&mut self) {
        let (path, root, draft) = (
            self.catalog.clone(),
            self.root.clone(),
            self.presets.pending().cloned(),
        );
        self.start("Generate JSON", "Generating public JSON…", move || {
            let mut catalog = store::load_or_create_catalog(&path)?;
            if let Some(draft) = draft {
                draft.apply(&mut catalog)?;
            }
            let output = selection::export_catalog_manifest(&catalog, &path, &root)?;
            Ok(TaskOutput::Status(format!("Saved {}", output.display())))
        });
    }

    fn upload(&mut self, include_files: bool) {
        let (path, root, drive, access, draft) = (
            self.catalog.clone(),
            self.root.clone(),
            self.drive.trim().to_owned(),
            self.access.clone(),
            self.presets.pending().cloned(),
        );
        self.start(
            "Upload & publish",
            if include_files {
                "Uploading selected files and verifying public copies…"
            } else {
                "Publishing preset changes…"
            },
            move || {
                let _lock = draft.as_ref().map(|_| store::lock_catalog(&path)).transpose()?;
                let mut catalog = store::load_or_create_catalog(&path)?;
                if let Some(draft) = &draft {
                    draft.apply(&mut catalog)?;
                }
                let runtime = publisher_runtime()?;
                if include_files {
                    runtime.block_on(publish::selected(&catalog, &root, &drive, &access))?;
                } else {
                    runtime.block_on(publish::presets_only(&catalog, &drive, &access))?;
                }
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
            Ok(Ok(TaskOutput::Trashed(Ok(inventory)))) => {
                self.apply_inventory(inventory);
                "File moved to Proton Drive Trash".into()
            }
            Ok(Ok(TaskOutput::Trashed(Err(error)))) => {
                self.remote = None;
                self.errors
                    .record("Refresh after moving file to Trash", &error, &self.access);
                "File moved to Trash. Refresh remote to reload the inventory.".into()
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
                && let Some(field) = picker.bundle_field
            {
                if matches!(&event, Event::Key(key) if matches!(key.code, KeyCode::Esc | KeyCode::Enter))
                {
                    picker.bundle_field = None;
                } else {
                    let target = match field {
                        BundleField::Name => &mut picker.name,
                        BundleField::Version => &mut picker.version,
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
            } else if app.view == View::Remote {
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
                match key.code {
                    KeyCode::Esc => app.picker = None,
                    KeyCode::Char('a' | 'A') => app.save(),
                    KeyCode::Char('l' | 'L') => screen = Screen::Errors,
                    KeyCode::Char('t' | 'T') if picker.bundle => picker.select_all_files(),
                    KeyCode::Char('d' | 'D') if picker.bundle => picker.files.clear(),
                    KeyCode::Char('n' | 'N') if picker.bundle => {
                        picker.bundle_field = Some(BundleField::Name)
                    }
                    KeyCode::Char('m' | 'M') if picker.bundle => {
                        picker.bundle_field = Some(BundleField::Version)
                    }
                    KeyCode::Up => picker.cursor = picker.cursor.saturating_sub(1),
                    KeyCode::Down => {
                        picker.cursor = (picker.cursor + 1).min(picker.rows.len().saturating_sub(1))
                    }
                    KeyCode::Enter | KeyCode::Char(' ' | 's' | 'S') => picker.toggle(picker.cursor),
                    _ => {}
                }
            } else if upload_confirmed {
                upload_confirmed = false;
                let presets_pending = app.presets.pending().is_some();
                match key.code {
                    KeyCode::Char('y' | 'Y') => app.upload(!presets_pending),
                    KeyCode::Char('a' | 'A') if presets_pending && app.rows().next().is_some() => {
                        app.upload(true)
                    }
                    _ => {}
                }
            } else {
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
                    KeyCode::Char('v' | 'V') => screen = Screen::About(0),
                    KeyCode::Char('s' | 'S') => screen = app.settings(),
                    KeyCode::Char('l' | 'L') => screen = Screen::Errors,
                    KeyCode::Char('h' | 'H') => screen = Screen::Help(0),
                    KeyCode::Char('e') => app.show_picker(false),
                    KeyCode::Char('b') => app.show_picker(true),
                    KeyCode::Char('g') => app.generate(),
                    KeyCode::Char('c' | 'C') => app.check_setup(),
                    KeyCode::Char('p' | 'P') => app.open_presets(),
                    KeyCode::Char('r' | 'R') => app.show_remote(&mut screen),
                    KeyCode::Char('u' | 'U') if app.can_publish() => {
                        upload_confirmed = app.prepare_upload(&mut screen);
                    }
                    _ => {}
                }
            }
        }
    })
}

#[cfg(feature = "tui")]
fn draw(frame: &mut Frame<'_>, app: &mut Sharing, confirm: bool, screen: &mut Screen, herd: &Herd) {
    let (r, g, b) = startup::CLASSIC_ACCENT;
    let accent = Color::Rgb(r, g, b);
    let expanded_errors = matches!(screen, Screen::Errors);
    let [banner, list, footer, errors, status_bar] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(1),
        Constraint::Length(4),
        Constraint::Length(if expanded_errors {
            0
        } else if matches!(screen, Screen::Settings(_)) {
            4
        } else {
            (frame.area().height / 5).clamp(4, 8)
        }),
        Constraint::Length(3),
    ])
    .areas(frame.area());
    frame.render_widget(
        Paragraph::new(brand_lines("B-for-Brahmin • Publisher")).style(Style::new().fg(accent)),
        banner,
    );
    let status = app
        .picker
        .as_ref()
        .map_or(app.status.as_str(), |picker| &picker.status);
    let status = if status.is_empty() { "Ready" } else { status };
    frame.render_widget(
        presentation::tui_status(herd, status, status_bar.width),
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
        View::Presets => Some(app.presets.draw(frame, list, &app.state, accent)),
        View::Remote => {
            if let Some(target) = &app.trash_target {
                let text = format!(
                    "Move this remote file to Proton Drive Trash?\n{}\n{}",
                    presentation::terminal_text(&target.label),
                    target.impact
                );
                frame.render_widget(
                    Paragraph::new(text)
                        .block(Block::bordered().title("Confirm remote deletion"))
                        .wrap(Wrap { trim: false }),
                    list,
                );
                Some("Y Move to Trash    N / Esc Cancel")
            } else {
                if let Some(inventory) = &app.remote {
                    inventory.tui(frame, list, &mut app.remote_selection);
                } else {
                    frame.render_widget(
                        Paragraph::new("Remote inventory has not loaded.")
                            .block(Block::bordered().title("Show remote")),
                        list,
                    );
                }
                Some(
                    "↑↓ Select file    Del / D Delete    R Refresh remote    L Error log    Esc Back",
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
        let list = if picker.bundle {
            let [fields, list] =
                Layout::vertical([Constraint::Length(3), Constraint::Min(1)]).areas(list);
            let [name, version] =
                Layout::horizontal([Constraint::Percentage(65), Constraint::Percentage(35)])
                    .areas(fields);
            let name_value = if picker.name.is_empty()
                && !matches!(picker.bundle_field, Some(BundleField::Name))
            {
                "(uses first selected filename)"
            } else {
                &picker.name
            };
            for (area, title, value, active) in [
                (
                    name,
                    "Bundle name · N",
                    name_value,
                    matches!(picker.bundle_field, Some(BundleField::Name)),
                ),
                (
                    version,
                    "Version · M",
                    &picker.version,
                    matches!(picker.bundle_field, Some(BundleField::Version)),
                ),
            ] {
                let value = presentation::terminal_text(value);
                let block = Block::bordered().title(title);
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
                let mark = if picker.checked(row) { "x" } else { " " };
                let kind = if matches!(row, Choice::Mod { .. }) {
                    "Mod"
                } else {
                    "File"
                };
                format!("[{mark}] {kind}  {:?}", row.label())
            })
            .collect();
        frame.render_stateful_widget(
            List::new(rows)
                .highlight_style(Style::new().fg(Color::Black).bg(accent))
                .block(Block::bordered().title(if picker.bundle {
                    format!(
                        "Bundle files · {} of {} selected",
                        picker.files.len(),
                        picker.rows.len()
                    )
                } else {
                    "Select mods and files".to_owned()
                })),
            list,
            &mut picker.terminal_list,
        );
        let controls = if picker.bundle_field.is_some() {
            "Type or paste    Ctrl+U Clear    Enter / Esc Finish editing".to_owned()
        } else if picker.bundle {
            "N Edit name    M Edit version    T Select all    D Deselect all\nEnter / Space Toggle file    A Add bundle    Esc Cancel".to_owned()
        } else {
            format!(
                "{}\nEnter / Space Select    A Add to list    Esc Cancel",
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
            Paragraph::new(results.join("\n")).block(Block::bordered().title("Proton Drive setup")),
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
    let block = Block::bordered().title(format!("Upload list · {pending} pending preset changes"));
    if app.rows().next().is_none() {
        frame.render_widget(
            Paragraph::new(
                "Press E to select files or imported mods, or B to make a downloadable mod bundle.",
            )
            .block(block)
            .wrap(Wrap { trim: true }),
            list,
        );
    } else {
        frame.render_widget(List::new(app.rows()).block(block), list);
    }
    let keys = if confirm && pending > 0 {
        if app.rows().next().is_some() {
            "Y Publish presets only    A Publish presets and selected files    Esc Cancel"
        } else {
            "Y Publish presets only    Esc Cancel"
        }
    } else if confirm {
        "Y Upload to this public folder    Any other key Cancel"
    } else {
        "P Presets    R Show remote    U Upload & publish    G Generate JSON\nE Select    B New mod bundle    C Check Drive    S Settings\nH Help    L Error log    V About    Q Quit"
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

#[cfg(feature = "tui")]
fn brand_lines(title: &str) -> Vec<ratatui::text::Line<'static>> {
    startup::terminal_logo()
        .into_iter()
        .enumerate()
        .map(|(index, pixels)| {
            use ratatui::text::{Line, Span};
            let mut spans: Vec<_> = pixels
                .into_iter()
                .map(|pixel| match pixel {
                    Some((r, g, b)) => Span::styled(" ", Style::new().bg(Color::Rgb(r, g, b))),
                    None => Span::raw(" "),
                })
                .collect();
            if index == 1 {
                spans.push(Span::raw(format!("  {title}")));
            }
            Line::from(spans)
        })
        .collect()
}

#[cfg(feature = "gui")]
pub fn gui(catalog: &Path, mods_root: &Path) -> Result<()> {
    let app = Sharing::open(catalog, mods_root)?;
    let icon = egui::IconData {
        rgba: startup::LOGO_RGBA.to_vec(),
        width: 64,
        height: 64,
    };
    eframe::run_native(
        "B-for-Brahmin Publisher",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([760.0, 570.0])
                .with_icon(icon),
            ..Default::default()
        },
        Box::new(move |context| {
            let mut visuals = egui::Visuals::dark();
            let (r, g, b) = startup::CLASSIC_BACKGROUND;
            visuals.panel_fill = egui::Color32::from_rgb(r, g, b);
            let (r, g, b) = startup::CLASSIC_ACCENT;
            let accent = egui::Color32::from_rgb(r, g, b);
            visuals.selection.bg_fill = egui::Color32::from_rgb(r / 3, g / 3, b / 3);
            visuals.selection.stroke = egui::Stroke::new(1.0, accent);
            visuals.hyperlink_color = accent;
            visuals.text_edit_bg_color = Some(egui::Color32::from_rgb(31, 39, 34));
            visuals.widgets.inactive.bg_stroke =
                egui::Stroke::new(1.0, egui::Color32::from_gray(140));
            context.egui_ctx.set_visuals(visuals);
            let screen = if app.access.link.is_empty() {
                app.settings()
            } else {
                Screen::Main
            };
            Ok(Box::new(Desktop {
                app,
                confirm: false,
                screen,
                herd: Herd::new(),
                logo: context.egui_ctx.load_texture(
                    "brahmin-logo",
                    egui::ColorImage::from_rgba_unmultiplied([64, 64], startup::LOGO_RGBA),
                    egui::TextureOptions::NEAREST,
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
    screen: Screen,
    herd: Herd,
    logo: egui::TextureHandle,
}

#[cfg(feature = "gui")]
impl eframe::App for Desktop {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let Self {
            app,
            confirm,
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
        if !matches!(screen, Screen::Errors) {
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
        ui.horizontal(|ui| {
            ui.image((logo.id(), egui::vec2(42.0, 42.0)));
            ui.heading("B-for-Brahmin Publisher");
        });
        presentation::gui_navigation(ui, screen, "Upload list", app.task.is_none(), || {
            app.settings()
        });
        if !matches!(screen, Screen::Main) {
            *confirm = false;
        }
        match screen {
            Screen::Settings(form) => {
                if form.gui(ui) && app.apply_settings(form) {
                    *screen = Screen::Main;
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
        match app.view {
            View::Presets => {
                if ui.button("Back to upload list").clicked() {
                    app.view = View::Upload;
                }
                if let Err(error) = app.presets.gui(ui, &app.state) {
                    app.status = app.errors.record("Edit preset", &error, &app.access);
                }
                return;
            }
            View::Remote => {
                if let Some(target) = &app.trash_target {
                    ui.heading("Move remote file to Trash?");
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
                    if ui.button("Back to upload list").clicked() {
                        app.view = View::Upload;
                    }
                    if ui
                        .add_enabled(app.task.is_none(), egui::Button::new("Refresh remote"))
                        .clicked()
                    {
                        app.show_remote(screen);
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
            ui.label(app.root.display().to_string());
            if picker.bundle {
                ui.heading("New mod bundle");
                egui::Grid::new("bundle_fields")
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        for (label, value, hint, width) in [
                            (
                                "Bundle name",
                                &mut picker.name,
                                "Uses first selected filename if blank",
                                300.0,
                            ),
                            ("Version", &mut picker.version, "e.g. 1.0.0", 120.0),
                        ] {
                            let label = ui.label(label);
                            ui.add(
                                egui::TextEdit::singleline(value)
                                    .hint_text(hint)
                                    .desired_width(width),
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
            let mut save = false;
            let mut cancel = false;
            let mut toggle = None;
            let mut focus = picker.cursor;
            ui.horizontal(|ui| {
                if !picker.bundle
                    && ui
                        .add_enabled(
                            !picker.rows.is_empty(),
                            egui::Button::new("Select / deselect"),
                        )
                        .clicked()
                {
                    toggle = Some(picker.cursor);
                }
                let label = if picker.bundle {
                    "Add bundle to upload list"
                } else {
                    "Add to upload list"
                };
                save = ui
                    .add_enabled(
                        !picker.bundle || !picker.files.is_empty(),
                        egui::Button::new(label),
                    )
                    .clicked();
                cancel = ui.button("Cancel").clicked();
            });
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (index, row) in picker.rows.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let mut checked = picker.checked(row);
                        if picker.bundle {
                            if ui.checkbox(&mut checked, row.label()).changed() {
                                toggle = Some(index);
                            }
                            return;
                        }
                        if ui.checkbox(&mut checked, "").changed() {
                            toggle = Some(index);
                        }
                        if ui
                            .selectable_label(
                                picker.cursor == index,
                                if matches!(row, Choice::Mod { .. }) {
                                    format!("Mod  {}", row.label())
                                } else {
                                    row.label().to_owned()
                                },
                            )
                            .clicked()
                        {
                            focus = index;
                        }
                    });
                }
            });
            picker.cursor = focus;
            if let Some(index) = toggle {
                picker.toggle(index);
            }
            if save {
                app.save();
            } else if cancel {
                app.picker = None;
            }
            return;
        }

        ui.add_enabled_ui(app.task.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Presets…").clicked() {
                    *confirm = false;
                    app.open_presets();
                }
                if ui.button("Show remote").clicked() {
                    *confirm = false;
                    app.show_remote(screen);
                }
                if ui.button("Select files or mods…").clicked() {
                    *confirm = false;
                    app.show_picker(false);
                }
                if ui.button("New mod bundle…").clicked() {
                    *confirm = false;
                    app.show_picker(true);
                }
                if ui.button("Generate JSON").clicked() {
                    app.generate();
                }
            });
            ui.horizontal(|ui| {
                ui.label("Public Drive folder");
                ui.label(&app.drive);
                if ui.button("Check Proton Drive").clicked() {
                    *confirm = false;
                    app.check_setup();
                }
                if ui
                    .add_enabled(app.can_publish(), egui::Button::new("Upload & publish"))
                    .clicked()
                {
                    *confirm = app.prepare_upload(screen);
                }
            });
            if *confirm {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("Publish to {}?", app.drive));
                    if app.presets.pending().is_some() {
                        if ui.button("Publish presets only").clicked() {
                            app.upload(false);
                            *confirm = false;
                        }
                        if ui
                            .add_enabled(
                                app.rows().next().is_some(),
                                egui::Button::new("Publish presets and selected files"),
                            )
                            .clicked()
                        {
                            app.upload(true);
                            *confirm = false;
                        }
                    } else if ui.button("Confirm upload").clicked() {
                        app.upload(true);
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
        ui.heading("Upload list");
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
        if app.rows().next().is_none() {
            ui.label("Select files or imported mods, or make a downloadable mod bundle.");
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for row in app.rows() {
                ui.label(row);
            }
        });
    }
}
