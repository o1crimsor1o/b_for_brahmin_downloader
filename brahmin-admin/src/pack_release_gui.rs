use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use anyhow::{Context, Result, ensure};

use brahmin_core::{presentation, share_settings::ShareAccess};
use eframe::egui;

use crate::pack_publish::{
    self, CleanupMode, PublishControl, PublishProgress, PublishReview, ReleaseAction,
};

#[derive(Default)]
pub struct PackReleases {
    pack: String,
    root: String,
    seed: String,
    publication: String,
    report: String,
    cleanup_preview: Option<String>,
    confirm: Option<ReleaseAction>,
    source: String,
    backup_folder: String,
    signed_folder: Option<PathBuf>,
    task: Option<mpsc::Receiver<Result<TaskReport, String>>>,
    progress: Option<Arc<Mutex<Option<PublishProgress>>>>,
    publish_control: Option<Arc<PublishControl>>,
    draft: Option<PathBuf>,
    draft_destinations: Vec<String>,
    draft_review: Option<PublishReview>,
    approved_executables: BTreeSet<String>,
}

enum TaskReport {
    Release { preview: bool, text: String },
    Signed(PathBuf),
    Backup(String),
    DraftReview(PublishReview),
    Published(String),
}

impl PackReleases {
    pub fn new(drive: &str) -> Self {
        Self {
            pack: "fallout76".into(),
            root: std::env::var("BRAHMIN_PACK_DRIVE_ROOT").unwrap_or_else(|_| drive.into()),
            seed: std::env::var("BRAHMIN_PACK_SIGNING_SEED").unwrap_or_default(),
            backup_folder: std::env::var("BRAHMIN_PACK_BACKUP_DIR").unwrap_or_default(),
            source: std::env::var("BRAHMIN_INSTALLER_SOURCE").unwrap_or_else(|_| {
                std::env::current_exe()
                    .ok()
                    .into_iter()
                    .chain(std::env::current_dir().ok())
                    .find_map(|path| {
                        path.ancestors()
                            .find(|folder| installer_source(folder))
                            .and_then(Path::to_str)
                            .map(str::to_owned)
                    })
                    .unwrap_or_default()
            }),
            ..Self::default()
        }
    }

    pub fn open_draft(&mut self, path: PathBuf) {
        self.draft = None;
        self.draft_destinations.clear();
        self.draft_review = None;
        self.approved_executables.clear();
        self.cleanup_preview = None;
        self.confirm = None;
        match crate::pack_manifest::draft_contents(&path) {
            Ok((pack, destinations)) => {
                if self.pack != pack {
                    self.signed_folder = None;
                    self.publication.clear();
                }
                self.pack = pack;
                self.draft = Some(path);
                self.draft_destinations = destinations;
                self.report.clear();
            }
            Err(error) => self.report = format!("Could not open pack draft: {error:#}"),
        }
    }

    pub fn busy(&self) -> bool {
        self.task.is_some()
    }

    pub fn update_settings(&mut self, previous_drive: &str, drive: &str) {
        if self.root == previous_drive {
            self.root = drive.into();
        }
        self.draft_review = None;
        self.approved_executables.clear();
        self.cleanup_preview = None;
        self.confirm = None;
        self.signed_folder = None;
        self.report.clear();
    }

    pub fn show(&mut self, ui: &mut egui::Ui, access: &ShareAccess) {
        if let Some(task) = &self.task {
            match task.try_recv() {
                Ok(Ok(TaskReport::Release { preview, text })) => {
                    self.cleanup_preview = preview.then(|| text.clone());
                    self.report = text;
                    self.task = None;
                }
                Ok(Ok(TaskReport::Signed(folder))) => {
                    self.report = "Signed installer built and verified.".into();
                    self.signed_folder = Some(folder);
                    self.task = None;
                }
                Ok(Ok(TaskReport::Backup(report))) => {
                    self.report = report;
                    self.task = None;
                }
                Ok(Ok(TaskReport::DraftReview(review))) => {
                    self.draft_review = Some(review);
                    self.approved_executables.clear();
                    self.report.clear();
                    self.task = None;
                }
                Ok(Ok(TaskReport::Published(report))) => {
                    self.report = report;
                    self.draft = None;
                    self.task = None;
                }
                Ok(Err(error)) => {
                    self.report = error;
                    self.task = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.report = "The release operation ended unexpectedly.".into();
                    self.task = None;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ui.ctx().request_repaint_after(Duration::from_millis(100));
                    if ui.ctx().input(|input| input.viewport().close_requested()) {
                        ui.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    }
                }
            }
        }

        if self.task.is_none() {
            self.progress = None;
            self.publish_control = None;
        }
        if let Some(draft) = self.draft.clone() {
            self.show_draft(ui, access, &draft);
        } else {
            egui::ScrollArea::vertical().show(ui, |ui| self.show_home(ui, access));
        }
    }

    fn show_home(&mut self, ui: &mut egui::Ui, access: &ShareAccess) {
        presentation::gui_heading(ui, "Mod packs");
        let busy = self.busy();
        if ui
            .add_enabled(
                !busy && self.confirm.is_none(),
                egui::Button::new("Open Manager pack draft…"),
            )
            .clicked()
            && let Some(path) = rfd::FileDialog::new()
                .add_filter("Pack draft", &["json"])
                .pick_file()
        {
            self.open_draft(path);
            return;
        }

        if !self.report.is_empty() {
            ui.add(egui::Label::new(&self.report).selectable(true));
        }

        ui.add_enabled_ui(!busy && self.confirm.is_none(), |ui| {
            ui.collapsing("Build the Windows installer", |ui| {
                ui.label("Share this installer once. Your friends can reopen it for each pack update.");
                let label = ui.label("Downloader source folder");
                if ui.add(presentation::gui_text_input(&mut self.source)).labelled_by(label.id).changed() {
                    self.signed_folder = None;
                }
                if ui.button("Choose source folder…").clicked()
                    && let Some(path) = rfd::FileDialog::new().pick_folder()
                {
                    if let Some(path) = path.to_str() {
                        self.source = path.into();
                        self.signed_folder = None;
                    } else {
                        self.report = "The source folder path must be valid UTF-8.".into();
                    }
                }
                let ready = !self.source.trim().is_empty() && !self.seed.trim().is_empty()
                    && !self.pack.trim().is_empty() && !access.link.is_empty();
                if self.seed.trim().is_empty() {
                    ui.label("Choose a signing seed under Pack settings.");
                }
                if access.link.is_empty() {
                    ui.label("Enter the pack’s Viewer link in Proton Drive settings.");
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.add_enabled(ready, egui::Button::new("Build signed installer")).clicked() {
                        self.build_installer(ui, access);
                    }
                    if let Some(folder) = &self.signed_folder
                        && ui.button("Open installer folder").clicked()
                        && let Err(error) = Command::new("xdg-open").arg(folder).spawn()
                    {
                        self.report = format!("Could not open {}: {error}", folder.display());
                    }
                });
            });

            ui.collapsing("Pack settings", |ui| {
                self.release_settings(ui);
                let label = ui.label("Pack ID");
                if ui.add(presentation::gui_text_input(&mut self.pack)).labelled_by(label.id).changed() {
                    self.cleanup_preview = None;
                    self.signed_folder = None;
                    self.report.clear();
                }
            });

            ui.collapsing("Manage published releases", |ui| {
                let ready = [&self.pack, &self.root, &self.seed].iter().all(|value| !value.trim().is_empty())
                    && !access.link.is_empty();
                if !ready {
                    ui.label("Set the pack folder and seed in Pack settings and the Viewer link in Proton Drive settings.");
                }
                ui.add_enabled_ui(ready, |ui| {
                    if ui.button("View release history").clicked() {
                        self.start(ui, access, ReleaseAction::History);
                    }
                    let label = ui.label("Publication number from release history");
                    ui.add(presentation::gui_text_input(&mut self.publication)).labelled_by(label.id);
                    let publication = self.publication.trim().parse::<u64>().ok().filter(|number| *number > 0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.add_enabled(publication.is_some(), egui::Button::new("Restore earlier release…")).clicked()
                            && let Some(publication) = publication
                        {
                            self.confirm = Some(ReleaseAction::Rollback(publication));
                        }
                        if ui.button("Clear Live Production…").clicked() {
                            self.confirm = Some(ReleaseAction::Retire);
                        }
                    });
                    ui.collapsing("Remove unused files", |ui| {
                        if ui.add_enabled(publication.is_some(), egui::Button::new("Stop keeping this older release…")).clicked()
                            && let Some(publication) = publication
                        {
                            self.confirm = Some(ReleaseAction::Forget(publication));
                        }
                        if ui.button("Preview unused files").clicked() {
                            self.start(ui, access, ReleaseAction::Cleanup(CleanupMode::Preview));
                        }
                        if let Some(report) = &self.cleanup_preview
                            && ui.button("Move reviewed files to Trash…").clicked()
                        {
                            self.confirm = Some(ReleaseAction::Cleanup(CleanupMode::Reviewed(report.clone())));
                        }
                    });
                });
            });

            ui.collapsing("Back up publishing keys and release history", |ui| {
                let label = ui.label("Private backup folder");
                ui.add(presentation::gui_text_input(&mut self.backup_folder)).labelled_by(label.id);
                if ui.button("Choose backup folder…").clicked()
                    && let Some(path) = rfd::FileDialog::new().pick_folder()
                {
                    if let Some(path) = path.to_str() {
                        self.backup_folder = path.into();
                    } else {
                        self.report = "The backup folder path must be valid UTF-8.".into();
                    }
                }
                let ready = [&self.backup_folder, &self.seed, &self.pack, &self.root].iter().all(|value| !value.trim().is_empty());
                if ui.add_enabled(ready, egui::Button::new("Create private backup")).clicked() {
                    self.backup(ui, access);
                }
            });
        });
        if let Some(action) = &self.confirm {
            let prompt = match action {
                ReleaseAction::Rollback(number) => {
                    format!("Republish the files from publication {number} as the current release?")
                }
                ReleaseAction::Forget(number) => format!(
                    "Stop retaining publication {number}? Its unreferenced files become eligible for cleanup after seven days."
                ),
                ReleaseAction::Retire => format!(
                    "Clear live production for {} in {}? The installer will stop offering this pack until you publish or restore a release. Existing installations remain usable.",
                    self.pack.trim(),
                    self.root.trim()
                ),
                _ => "Move the files in the cleanup preview to Proton Drive Trash?".into(),
            };
            let confirm_label = if matches!(action, ReleaseAction::Retire) {
                "Clear Live Production"
            } else {
                "Confirm"
            };
            ui.label(prompt);
            ui.horizontal(|ui| {
                if ui.button(confirm_label).clicked()
                    && let Some(action) = self.confirm.take()
                {
                    self.start(ui, access, action);
                }
                if ui.button("Cancel").clicked() {
                    self.confirm = None;
                }
            });
        }
    }

    fn release_settings(&mut self, ui: &mut egui::Ui) {
        let label = ui.label("Pack folder in Proton Drive");
        let changed = ui
            .add(presentation::gui_text_input(&mut self.root))
            .labelled_by(label.id)
            .on_hover_text("The authenticated path for the folder shared by the Viewer link")
            .changed();
        if changed {
            self.report.clear();
        }
        let seed_changed = self.signing_seed_field(ui);
        if changed || seed_changed {
            self.draft_review = None;
            self.approved_executables.clear();
            self.cleanup_preview = None;
            self.signed_folder = None;
        }
    }

    fn signing_seed_field(&mut self, ui: &mut egui::Ui) -> bool {
        let label = ui.label("Signing seed file");
        let edited = ui
            .add(presentation::gui_text_input(&mut self.seed))
            .labelled_by(label.id)
            .changed();
        if edited {
            self.report.clear();
        }
        let mut changed = edited;
        ui.horizontal_wrapped(|ui| {
            if ui.button("Choose existing seed…").clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .set_title("Choose a signing seed")
                    .pick_file()
            {
                if let Some(path) = path.to_str() {
                    self.seed = path.into();
                    self.report.clear();
                    changed = true;
                } else {
                    self.report = "The signing seed path must be valid UTF-8.".into();
                }
            }
            if ui
                .add_enabled(
                    self.seed.trim().is_empty(),
                    egui::Button::new("Create signing seed…"),
                )
                .on_hover_text("Create a private signing seed for a new pack")
                .clicked()
            {
                let mut dialog = rfd::FileDialog::new()
                    .set_title("Save a private signing seed for a new pack")
                    .set_file_name("brahmin-pack.seed");
                if let Some(user_dirs) = directories::UserDirs::new() {
                    dialog = dialog.set_directory(user_dirs.home_dir());
                }
                if let Some(path) = dialog.save_file() {
                    if let Some(name) = path.to_str() {
                        match crate::create_pack_seed(&path) {
                            Ok(()) => {
                                self.seed = name.into();
                                self.report =
                                    "Signing seed created. Keep the file private and back it up."
                                        .into();
                                changed = true;
                            }
                            Err(error) => {
                                self.report = format!("Could not create signing seed: {error:#}")
                            }
                        }
                    } else {
                        self.report = "The signing seed path must be valid UTF-8.".into();
                    }
                }
            }
        });
        changed
    }

    fn show_draft(&mut self, ui: &mut egui::Ui, access: &ShareAccess, draft: &Path) {
        presentation::gui_heading(ui, "Review mod pack");
        ui.label(
            draft
                .file_name()
                .unwrap_or(draft.as_os_str())
                .to_string_lossy(),
        )
        .on_hover_text(draft.display().to_string());
        let busy = self.busy();
        let needs_settings = self.root.trim().is_empty() || self.seed.trim().is_empty();
        ui.add_enabled_ui(!busy, |ui| {
            egui::CollapsingHeader::new("Pack settings")
                .default_open(needs_settings)
                .show(ui, |ui| {
                    self.release_settings(ui);
                });
        });
        let ready = !needs_settings && !access.link.is_empty();
        if access.link.is_empty() {
            ui.label("Enter the pack’s Viewer link in Proton Drive settings.");
        } else if needs_settings {
            ui.label("Choose the pack folder and signing seed to preview the update.");
        }
        let can_publish = self.draft_review.as_ref().is_some_and(|review| {
            !review.changes.no_changes
                && review.manifest.files.iter().all(|file| {
                    !executable(&file.destination)
                        || self.approved_executables.contains(&install_path(file))
                })
        });
        let mut back = false;
        ui.horizontal_wrapped(|ui| {
            back = ui
                .add_enabled(!busy, egui::Button::new("Back to mod packs"))
                .clicked();
            if ui
                .add_enabled(!busy && ready, egui::Button::new("Preview pack update"))
                .clicked()
            {
                self.start_draft(ui, access, draft, None);
            }
            if ui
                .add_enabled(!busy && can_publish, egui::Button::new("Publish pack"))
                .clicked()
                && let Some(review) = self.draft_review.take()
            {
                self.start_draft(ui, access, draft, Some(review));
            }
        });
        if let Some(control) = &self.publish_control {
            if control.abort_requested() {
                ui.label("Stopping publish…");
            } else if ui
                .add_enabled(control.can_abort(), egui::Button::new("Abort publish"))
                .on_disabled_hover_text("Publisher is finalizing the current release.")
                .clicked()
            {
                control.request_abort();
            }
        }
        if let Some(progress) = self
            .progress
            .as_ref()
            .and_then(|progress| progress.lock().ok())
            .as_deref()
            .and_then(Option::as_ref)
        {
            ui.strong(&progress.message);
            let seconds = progress.started.elapsed().as_secs();
            ui.label(format!(
                "Time in this step: {}:{:02}",
                seconds / 60,
                seconds % 60
            ));
            if let Some(payloads) = progress
                .payloads
                .filter(|payloads| payloads.total_files > 0)
            {
                use brahmin_core::size::format_bytes;

                let fraction = if payloads.total_bytes > 0 {
                    payloads.bytes_uploaded as f32 / payloads.total_bytes as f32
                } else {
                    payloads.uploaded as f32 / payloads.total_files as f32
                };
                ui.strong(format!(
                    "{} / {} uploaded · {} / {} payloads",
                    format_bytes(payloads.bytes_uploaded),
                    format_bytes(payloads.total_bytes),
                    payloads.uploaded,
                    payloads.total_files,
                ));
                ui.scope(|ui| {
                    let (track, fill) = if ui.visuals().dark_mode {
                        (
                            egui::Color32::from_rgb(38, 50, 68),
                            egui::Color32::from_rgb(125, 211, 252),
                        )
                    } else {
                        (
                            egui::Color32::from_rgb(220, 231, 238),
                            egui::Color32::from_rgb(7, 89, 133),
                        )
                    };
                    ui.visuals_mut().extreme_bg_color = track;
                    ui.add(
                        egui::ProgressBar::new(fraction)
                            .fill(fill)
                            .desired_height(12.0),
                    );
                });
                if let Some(speed) = payloads.last_bytes_per_second {
                    ui.label(format!(
                        "Last payload upload: {}/s average",
                        format_bytes(speed)
                    ));
                }
            }
        } else if !self.report.is_empty() {
            ui.label(&self.report);
        }
        if let Some(review) = &self.draft_review {
            let changes = &review.changes;
            if changes.no_changes {
                ui.strong("No changes to publish.");
            }
            ui.label(format!(
                "{} payloads to upload ({}) · {} reused · {} install paths removed",
                changes.uploads.len(),
                brahmin_core::size::format_bytes(changes.upload_bytes),
                changes.reused.len(),
                changes.removed.len()
            ));
            if changes.staging_bytes > 0 {
                ui.label(format!(
                    "Local staging: {}",
                    brahmin_core::size::format_bytes(changes.staging_bytes)
                ));
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                if !changes.no_changes
                    && review
                        .manifest
                        .files
                        .iter()
                        .any(|file| executable(&file.destination))
                {
                    egui::CollapsingHeader::new("Approve executable files")
                        .default_open(true)
                        .show(ui, |ui| {
                            ui.label("Approve each executable to enable Publish pack.");
                            for file in review
                                .manifest
                                .files
                                .iter()
                                .filter(|file| executable(&file.destination))
                            {
                                let label = install_path(file);
                                let mut approved = self.approved_executables.contains(&label);
                                if ui.checkbox(&mut approved, &label).changed() {
                                    if approved {
                                        self.approved_executables.insert(label);
                                    } else {
                                        self.approved_executables.remove(&label);
                                    }
                                }
                            }
                        });
                }
                if !changes.removed.is_empty() {
                    ui.collapsing("Files removed on update", |ui| {
                        for file in &changes.removed {
                            ui.label(install_path(file));
                        }
                    });
                }
                ui.collapsing(
                    format!("All install files ({})", review.manifest.files.len()),
                    |ui| {
                        for file in &review.manifest.files {
                            ui.label(install_path(file));
                        }
                    },
                );
            });
        }
        if self.draft_review.is_none() && !busy {
            ui.separator();
            ui.strong(format!("Pack files ({})", self.draft_destinations.len()));
            egui::ScrollArea::vertical().show(ui, |ui| {
                for path in &self.draft_destinations {
                    ui.label(path);
                }
            });
        }
        if back {
            self.draft = None;
            self.draft_review = None;
            self.approved_executables.clear();
            self.report.clear();
        }
    }

    fn start_draft(
        &mut self,
        ui: &egui::Ui,
        access: &ShareAccess,
        draft: &Path,
        review: Option<PublishReview>,
    ) {
        let draft = draft.to_owned();
        let seed = PathBuf::from(self.seed.trim());
        let root = self.root.trim().to_owned();
        let access = access.clone();
        let ctx = ui.ctx().clone();
        let (send, receive) = mpsc::channel();
        self.draft_review = None;
        self.approved_executables.clear();
        self.report = if review.is_some() {
            "Publishing pack…".into()
        } else {
            "Checking local files and the current Proton release…".into()
        };
        self.task = Some(receive);
        let control = review.as_ref().map(|_| Arc::new(PublishControl::default()));
        self.publish_control.clone_from(&control);
        let state = Arc::new(Mutex::new(None));
        self.progress = Some(Arc::clone(&state));
        std::thread::spawn(move || {
            let mut progress = |update| {
                if let Ok(mut state) = state.lock() {
                    *state = Some(update);
                }
                ctx.request_repaint();
            };
            let result = (|| -> Result<TaskReport> {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                match review {
                    Some(review) => runtime
                        .block_on(pack_publish::publish_review(
                            &draft,
                            review,
                            &seed,
                            &root,
                            &access,
                            &mut progress,
                            control.as_deref().context("missing publish control")?,
                        ))
                        .map(TaskReport::Published),
                    None => runtime
                        .block_on(pack_publish::prepare_review(
                            &draft,
                            &seed,
                            &root,
                            &access,
                            &mut progress,
                        ))
                        .map(TaskReport::DraftReview),
                }
            })()
            .map_err(|error| access.redact(&format!("{error:#}")));
            let _ = send.send(result);
            ctx.request_repaint();
        });
    }

    fn start(&mut self, ui: &egui::Ui, access: &ShareAccess, action: ReleaseAction) {
        let pack = self.pack.trim().to_owned();
        let root = self.root.trim().to_owned();
        let seed = PathBuf::from(self.seed.trim());
        let access = access.clone();
        let ctx = ui.ctx().clone();
        let (send, receive) = mpsc::channel();
        self.cleanup_preview = None;
        self.report = "Contacting Proton Drive…".into();
        self.task = Some(receive);
        std::thread::spawn(move || {
            let preview = matches!(action, ReleaseAction::Cleanup(CleanupMode::Preview));
            let result = (|| -> anyhow::Result<String> {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let mut output = Vec::new();
                runtime.block_on(pack_publish::manage(
                    &seed,
                    &root,
                    &pack,
                    action,
                    &access,
                    &mut output,
                ))?;
                Ok(String::from_utf8(output)?)
            })()
            .map_err(|error| access.redact(&format!("{error:#}")));
            let _ = send.send(result.map(|text| TaskReport::Release { preview, text }));
            ctx.request_repaint();
        });
    }

    fn backup(&mut self, ui: &egui::Ui, access: &ShareAccess) {
        let seed = PathBuf::from(self.seed.trim());
        let folder = PathBuf::from(self.backup_folder.trim());
        let pack = self.pack.trim().to_owned();
        let root = self.root.trim().to_owned();
        let access = access.clone();
        let ctx = ui.ctx().clone();
        let (send, receive) = mpsc::channel();
        self.report = "Saving a private recovery backup…".into();
        self.task = Some(receive);
        std::thread::spawn(move || {
            let result = crate::pack_recovery::backup(&seed, &folder, &pack, &root, &access)
                .map(|saved| TaskReport::Backup(crate::pack_recovery::summary(&saved)))
                .map_err(|error| access.redact(&format!("{error:#}")));
            let _ = send.send(result);
            ctx.request_repaint();
        });
    }

    fn build_installer(&mut self, ui: &egui::Ui, access: &ShareAccess) {
        let source = PathBuf::from(self.source.trim());
        let pack = self.pack.trim().to_owned();
        let seed = PathBuf::from(self.seed.trim());
        let access = access.clone();
        let ctx = ui.ctx().clone();
        let (send, receive) = mpsc::channel();
        self.signed_folder = None;
        self.report = "Building, signing, and verifying the Windows installer…".into();
        self.task = Some(receive);
        std::thread::spawn(move || {
            let result = (|| -> Result<PathBuf> {
                access.validate("Set the pack's Viewer link in Settings.")?;
                ensure!(
                    access.password.is_empty(),
                    "Use a Viewer link without a separate password for the reusable installer."
                );
                for (variable, description) in [
                    (
                        "BRAHMIN_AUTHENTICODE_P12",
                        "Windows signing certificate file",
                    ),
                    (
                        "BRAHMIN_AUTHENTICODE_PASSWORD_FILE",
                        "certificate password file",
                    ),
                    ("BRAHMIN_AUTHENTICODE_TIMESTAMP_URL", "timestamp service"),
                ] {
                    ensure!(
                        std::env::var_os(variable).is_some_and(|value| !value.is_empty()),
                        "Set {variable} for the {description} before opening Publisher."
                    );
                }
                let source = source
                    .canonicalize()
                    .context("Open the Downloader source checkout")?;
                ensure!(
                    installer_source(&source),
                    "Choose a Downloader source checkout with signed installer packaging."
                );
                let mut seed = crate::read_pack_seed(&seed)?;
                let public_key = brahmin_core::release::SignedRelease::public_key_for_seed(&seed);
                seed.fill(0);
                let output = Command::new("make")
                    .current_dir(&source)
                    .args(["windows-pack-installer-signed", "TARGET_DIR=target"])
                    .env("BRAHMIN_INSTALLER_PACK_ID", pack)
                    .env("BRAHMIN_INSTALLER_PUBLIC_KEY", public_key)
                    .env("BRAHMIN_INSTALLER_VIEWER_LINK", &access.link)
                    .output()
                    .context("Run make from the Downloader checkout")?;
                if !output.status.success() {
                    let error = String::from_utf8_lossy(&output.stderr);
                    let tail: Vec<_> = error.lines().rev().take(10).collect();
                    anyhow::bail!(
                        "Installer build or signing failed.
{}",
                        tail.into_iter().rev().collect::<Vec<_>>().join(
                            "
"
                        )
                    );
                }
                let folder = source.join("target/windows-pack-signed");
                ensure!(
                    folder.join("brahmin-pack-installer.exe").is_file(),
                    "The build did not produce the signed installer."
                );
                Ok(folder)
            })()
            .map(TaskReport::Signed)
            .map_err(|error| access.redact(&format!("{error:#}")));
            let _ = send.send(result);
            ctx.request_repaint();
        });
    }
}

fn installer_source(folder: &Path) -> bool {
    folder.join("Makefile").is_file()
        && folder.join("scripts/sign-pack-installer.sh").is_file()
        && folder.join("brahmin-client/Cargo.toml").is_file()
}

fn install_path(file: &brahmin_core::pack::PackFile) -> String {
    use brahmin_core::pack::InstallRoot;

    let root = match file.root {
        InstallRoot::Game => "game",
        InstallRoot::Documents => "documents",
    };
    format!("{root}/{}", file.destination)
}

fn executable(destination: &str) -> bool {
    Path::new(destination)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["dll", "exe", "asi", "com", "bat", "cmd", "ps1"]
                .iter()
                .any(|kind| extension.eq_ignore_ascii_case(kind))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_a_pack_and_lists_install_paths_before_contacting_proton() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("draft.json");
        std::fs::write(
            &path,
            r#"{
            "pack_id": "fallout76",
            "version": "1",
            "files": [{"source":"local.ini","destination":"xscal.ini","root":"game"}]
        }"#,
        )?;
        let mut releases = PackReleases {
            root: "/my-files/Pack".into(),
            seed: "existing.seed".into(),
            ..Default::default()
        };
        releases.open_draft(path.clone());
        assert_eq!(releases.draft.as_deref(), Some(path.as_path()));
        assert_eq!(releases.draft_destinations, ["game/xscal.ini"]);
        assert_eq!(releases.root, "/my-files/Pack");
        assert_eq!(releases.seed, "existing.seed");
        assert!(!releases.busy());
        Ok(())
    }
}
