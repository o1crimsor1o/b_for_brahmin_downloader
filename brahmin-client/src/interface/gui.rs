use std::{env, path::PathBuf, time::Duration};

use anyhow::Result;
use eframe::egui;

use super::{Browser, Connection};

pub fn run(root: Option<PathBuf>) -> Result<()> {
    let application = Application {
        browser: Browser::new(),
        link: env::var("BRAHMIN_SHARE_URL").unwrap_or_default(),
        password: env::var("BRAHMIN_SHARE_PASSWORD").unwrap_or_default(),
        root: root.unwrap_or_default().to_string_lossy().into_owned(),
    };
    eframe::run_native(
        "B-for-Brahmin Downloader",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([780.0, 560.0]),
            ..Default::default()
        },
        Box::new(move |_| Ok(Box::new(application))),
    )
    .map_err(|error| anyhow::anyhow!("opening the downloader window: {error}"))
}

struct Application {
    browser: Browser,
    link: String,
    password: String,
    root: String,
}

impl eframe::App for Application {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.browser.poll();
        if self.browser.busy() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            if ui.ctx().input(|input| input.viewport().close_requested()) {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }

        ui.heading("Mod catalog");
        ui.add_enabled_ui(!self.browser.busy(), |ui| {
            egui::Grid::new("connection").show(ui, |ui| {
                ui.label("Proton Drive Viewer link");
                ui.add(
                    egui::TextEdit::singleline(&mut self.link)
                        .password(true)
                        .desired_width(420.0),
                );
                ui.end_row();
                ui.label("Share password (optional)");
                ui.add(
                    egui::TextEdit::singleline(&mut self.password)
                        .password(true)
                        .desired_width(420.0),
                );
                ui.end_row();
                ui.label("Mods directory");
                ui.add(egui::TextEdit::singleline(&mut self.root).desired_width(420.0));
                ui.end_row();
            });
            let catalog_matches_input =
                self.browser.connection.as_ref().is_some_and(|connection| {
                    connection.link == self.link.trim()
                        && connection.password.as_deref().unwrap_or_default() == self.password
                });
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !self.link.trim().is_empty(),
                        egui::Button::new("Load catalog"),
                    )
                    .clicked()
                {
                    self.browser.load(Connection {
                        link: self.link.trim().to_owned(),
                        password: (!self.password.is_empty()).then(|| self.password.clone()),
                    });
                }
                if ui
                    .add_enabled(
                        catalog_matches_input
                            && self.browser.selected_mod().is_some()
                            && !self.root.trim().is_empty(),
                        egui::Button::new("Download selected mod"),
                    )
                    .clicked()
                {
                    self.browser.install(PathBuf::from(self.root.trim()));
                }
            });
        });
        if !self.browser.status.is_empty() {
            ui.label(&self.browser.status);
        }
        if let Some(entry) = self
            .browser
            .selected_mod()
            .filter(|entry| !entry.requires.is_empty())
        {
            ui.label(format!("Prerequisites: {:?}", entry.requires));
        }
        ui.separator();
        if let Some(catalog) = &self.browser.catalog {
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (index, entry) in catalog.mods.iter().enumerate() {
                    if ui
                        .selectable_label(
                            self.browser.selected == index,
                            format!("{}  •  {}", entry.name, entry.version),
                        )
                        .clicked()
                    {
                        self.browser.selected = index;
                    }
                }
            });
        }
    }
}
