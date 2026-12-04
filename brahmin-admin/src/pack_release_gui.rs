use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    time::Duration,
};

use anyhow::{Context, Result, ensure};

use brahmin_core::{presentation, share_settings::ShareAccess};
use eframe::egui;

use crate::pack_publish::{self, CleanupMode, PublishReview, ReleaseAction};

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
    draft: Option<PathBuf>,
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
            source: std::env::var("BRAHMIN_INSTALLER_SOURCE").unwrap_or_else(|_| ".".into()),
            ..Self::default()
        }
    }

    pub fn open_draft(&mut self, path: PathBuf) {
        self.draft = Some(path);
        self.draft_review = None;
        self.approved_executables.clear();
        self.report.clear();
    }

    /// Returns true when the user returns to the upload list.
    pub fn show(&mut self, ui: &mut egui::Ui, access: &ShareAccess) -> bool {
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

        if let Some(draft) = self.draft.clone() {
            return self.show_draft(ui, access, &draft);
        }
        presentation::gui_heading(ui, "Pack releases");
        let busy = self.task.is_some();
        if ui
            .add_enabled(!busy, egui::Button::new("Back to upload list"))
            .clicked()
        {
            return true;
        }

        if ui
            .add_enabled(
                !busy && self.confirm.is_none(),
                egui::Button::new("Open pack draft…"),
            )
            .clicked()
            && let Some(path) = rfd::FileDialog::new()
                .add_filter("Pack draft", &["json"])
                .pick_file()
        {
            self.open_draft(path);
            return false;
        }

        ui.add_enabled_ui(!busy && self.confirm.is_none(), |ui| {
            for (label, value) in [
                ("Pack ID", &mut self.pack),
                ("Public Drive folder", &mut self.root),
            ] {
                let label = ui.label(label);
                if ui
                    .add(presentation::gui_text_input(value))
                    .labelled_by(label.id)
                    .changed()
                {
                    self.cleanup_preview = None;
                    self.signed_folder = None;
                    self.report.clear();
                }
            }
            if self.signing_seed_field(ui) {
                self.cleanup_preview = None;
                self.signed_folder = None;
            }
            let ready = [&self.pack, &self.root, &self.seed]
                .iter()
                .all(|value| !value.trim().is_empty());
            let label = ui.label("Publication number for rollback or removal from retention");
            ui.add(presentation::gui_text_input(&mut self.publication))
                .labelled_by(label.id);
            let publication = self
                .publication
                .trim()
                .parse::<u64>()
                .ok()
                .filter(|n| *n > 0);

            ui.add_enabled_ui(ready, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Release history").clicked() {
                        self.start(ui, access, ReleaseAction::History);
                    }
                    if let Some(publication) = publication {
                        if ui.button("Republish this publication…").clicked() {
                            self.confirm = Some(ReleaseAction::Rollback(publication));
                        }
                        if ui.button("Stop retaining this publication…").clicked() {
                            self.confirm = Some(ReleaseAction::Forget(publication));
                        }
                    }
                    if ui.button("Retire current release…").clicked() {
                        self.confirm = Some(ReleaseAction::Retire);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Preview cleanup").clicked() {
                        self.start(ui, access, ReleaseAction::Cleanup(CleanupMode::Preview));
                    }
                    if let Some(report) = &self.cleanup_preview
                        && ui.button("Move reviewed files to Trash…").clicked()
                    {
                        self.confirm = Some(ReleaseAction::Cleanup(CleanupMode::Reviewed(
                            report.clone(),
                        )));
                    }
                });
            });
        });
        ui.add_enabled_ui(!busy && self.confirm.is_none(), |ui| {
            ui.collapsing("Pack recovery backup", |ui| {
                let label = ui.label("Private backup folder");
                ui.add(presentation::gui_text_input(&mut self.backup_folder))
                    .labelled_by(label.id);
                let ready = [&self.backup_folder, &self.seed, &self.pack, &self.root]
                    .iter()
                    .all(|value| !value.trim().is_empty());
                if ui
                    .add_enabled(ready, egui::Button::new("Back up pack recovery files"))
                    .clicked()
                {
                    self.backup(ui, access);
                }
            });
            ui.collapsing("Windows installer", |ui| {
                let label = ui.label("Downloader source checkout");
                if ui
                    .add(presentation::gui_text_input(&mut self.source))
                    .labelled_by(label.id)
                    .changed()
                {
                    self.signed_folder = None;
                }
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            !self.source.trim().is_empty()
                                && !self.seed.trim().is_empty()
                                && !self.pack.trim().is_empty(),
                            egui::Button::new("Build signed EXE"),
                        )
                        .clicked()
                    {
                        self.build_installer(ui, access);
                    }
                    if let Some(folder) = &self.signed_folder
                        && ui.button("Open EXE Folder").clicked()
                        && let Err(error) = Command::new("xdg-open").arg(folder).spawn()
                    {
                        self.report = format!("Could not open {}: {error}", folder.display());
                    }
                });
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
                ReleaseAction::Retire => {
                    "Retire the current release? Existing installations remain usable.".into()
                }
                _ => "Move the files in the cleanup preview to Proton Drive Trash?".into(),
            };
            ui.label(prompt);
            ui.horizontal(|ui| {
                if ui.button("Confirm").clicked()
                    && let Some(action) = self.confirm.take()
                {
                    self.start(ui, access, action);
                }
                if ui.button("Cancel").clicked() {
                    self.confirm = None;
                }
            });
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add(egui::Label::new(&self.report).selectable(true));
        });
        false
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

    fn show_draft(&mut self, ui: &mut egui::Ui, access: &ShareAccess, draft: &Path) -> bool {
        presentation::gui_heading(ui, "Review mod pack");
        ui.label(draft.display().to_string());
        let busy = self.task.is_some();
        ui.add_enabled_ui(!busy, |ui| {
            for (label, value) in [("Public Drive folder", &mut self.root)] {
                let label = ui.label(label);
                if ui
                    .add(presentation::gui_text_input(value))
                    .labelled_by(label.id)
                    .changed()
                {
                    self.draft_review = None;
                    self.approved_executables.clear();
                    self.report.clear();
                }
            }
            if self.signing_seed_field(ui) {
                self.draft_review = None;
                self.approved_executables.clear();
            }
        });
        let ready = !self.root.trim().is_empty() && !self.seed.trim().is_empty();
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
                .add_enabled(!busy, egui::Button::new("Back to upload list"))
                .clicked();
            if ui
                .add_enabled(!busy && ready, egui::Button::new("Preview pack changes"))
                .clicked()
            {
                self.start_draft(ui, access, draft, None);
            }
            if ui
                .add_enabled(
                    !busy && can_publish,
                    egui::Button::new("Publish reviewed pack"),
                )
                .clicked()
                && let Some(review) = self.draft_review.take()
            {
                self.start_draft(ui, access, draft, Some(review));
            }
        });
        if !self.report.is_empty() {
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
                for file in &changes.removed {
                    ui.label(format!("Remove on update · {}", install_path(file)));
                }
                for file in &review.manifest.files {
                    let label = install_path(file);
                    if executable(&file.destination) {
                        let mut approved = self.approved_executables.contains(&label);
                        if ui
                            .checkbox(&mut approved, format!("Approve {label}"))
                            .changed()
                        {
                            if approved {
                                self.approved_executables.insert(label);
                            } else {
                                self.approved_executables.remove(&label);
                            }
                        }
                    } else {
                        ui.label(label);
                    }
                }
            });
        }
        back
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
        std::thread::spawn(move || {
            let result = (|| -> Result<TaskReport> {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                match review {
                    Some(review) => runtime
                        .block_on(pack_publish::publish_review(
                            &draft, review, &seed, &root, &access,
                        ))
                        .map(TaskReport::Published),
                    None => runtime
                        .block_on(pack_publish::prepare_review(&draft, &seed, &root, &access))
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
                    source.join("Makefile").is_file()
                        && source.join("scripts/sign-pack-installer.sh").is_file()
                        && source.join("brahmin-client/Cargo.toml").is_file(),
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
