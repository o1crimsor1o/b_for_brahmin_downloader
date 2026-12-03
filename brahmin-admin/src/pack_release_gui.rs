use std::{path::PathBuf, sync::mpsc, time::Duration};

use brahmin_core::{presentation, share_settings::ShareAccess};
use eframe::egui;

use crate::pack_publish::{self, CleanupMode, ReleaseAction};

#[derive(Default)]
pub struct PackReleases {
    pack: String,
    root: String,
    seed: String,
    publication: String,
    report: String,
    cleanup_preview: Option<String>,
    confirm: Option<ReleaseAction>,
    task: Option<mpsc::Receiver<(bool, Result<String, String>)>>,
}

impl PackReleases {
    pub fn new(drive: &str) -> Self {
        Self {
            pack: "fallout76".into(),
            root: std::env::var("BRAHMIN_PACK_DRIVE_ROOT").unwrap_or_else(|_| drive.into()),
            seed: std::env::var("BRAHMIN_PACK_SIGNING_SEED").unwrap_or_default(),
            ..Self::default()
        }
    }

    /// Returns true when the user returns to the upload list.
    pub fn show(&mut self, ui: &mut egui::Ui, access: &ShareAccess) -> bool {
        if let Some(task) = &self.task {
            match task.try_recv() {
                Ok((preview, Ok(report))) => {
                    self.cleanup_preview = preview.then(|| report.clone());
                    self.report = report;
                    self.task = None;
                }
                Ok((_, Err(error))) => {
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

        presentation::gui_heading(ui, "Pack releases");
        let busy = self.task.is_some();
        if ui
            .add_enabled(!busy, egui::Button::new("Back to upload list"))
            .clicked()
        {
            return true;
        }

        ui.add_enabled_ui(!busy && self.confirm.is_none(), |ui| {
            for (label, value) in [
                ("Pack ID", &mut self.pack),
                ("Public Drive folder", &mut self.root),
                ("Signing seed file", &mut self.seed),
            ] {
                let label = ui.label(label);
                if ui
                    .add(presentation::gui_text_input(value))
                    .labelled_by(label.id)
                    .changed()
                {
                    self.cleanup_preview = None;
                    self.report.clear();
                }
            }
            let ready = [&self.pack, &self.root, &self.seed]
                .iter()
                .all(|value| !value.trim().is_empty());
            let label = ui.label("Publication number");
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
                        if ui.button("Roll back").clicked() {
                            self.confirm = Some(ReleaseAction::Rollback(publication));
                        }
                        if ui.button("Stop retaining").clicked() {
                            self.confirm = Some(ReleaseAction::Forget(publication));
                        }
                    }
                    if ui.button("Retire current release").clicked() {
                        self.confirm = Some(ReleaseAction::Retire);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Preview cleanup").clicked() {
                        self.start(ui, access, ReleaseAction::Cleanup(CleanupMode::Preview));
                    }
                    if let Some(report) = &self.cleanup_preview
                        && ui.button("Move reviewed files to Trash").clicked()
                    {
                        self.confirm = Some(ReleaseAction::Cleanup(CleanupMode::Reviewed(
                            report.clone(),
                        )));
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
            let _ = send.send((preview, result));
            ctx.request_repaint();
        });
    }
}
