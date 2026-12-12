//! Draws the catalog window.

use std::{path::PathBuf, time::Duration};

use anyhow::Result;
use brahmin_core::{
    client_state::InstallState,
    manifest::Platform,
    presentation::{self, Herd, Screen},
    size::format_bytes,
    startup,
};

use super::{Browser, HELP, Tab};

/// Opens the window and returns when it is closed.
///
/// # Errors
///
/// Fails when the window cannot be opened.
pub fn run(root: Option<PathBuf>, apps_dir: Option<PathBuf>) -> Result<()> {
    let icon = egui::IconData {
        rgba: startup::GUI_LOGO_RGBA.to_vec(),
        width: startup::GUI_LOGO_SIZE as u32,
        height: startup::GUI_LOGO_SIZE as u32,
    };
    crate::window::run(
        "B for Brahmin Downloader",
        egui::ViewportBuilder::default()
            .with_inner_size([780.0, 560.0])
            .with_app_id("brahmin-client-gui")
            .with_icon(icon),
        move |context| {
            presentation::gui_style(context);
            let logo = context.load_texture(
                "brahmin-logo",
                egui::ColorImage::from_rgba_unmultiplied(
                    [startup::GUI_LOGO_SIZE; 2],
                    startup::GUI_LOGO_RGBA,
                ),
                egui::TextureOptions::LINEAR,
            );
            let application = Application {
                browser: Browser::new(root, apps_dir),
                logo,
                screen: Screen::Main,
                herd: Herd::new(),
            };
            Ok(application)
        },
    )
    .map_err(|error| anyhow::anyhow!("opening the downloader window: {error}"))
}

/// The window's contents.
struct Application {
    /// State of the catalog.
    browser: Browser,
    /// Logo in the header.
    logo: egui::TextureHandle,
    /// Current screen.
    screen: Screen,
    /// Animation above the status text.
    herd: Herd,
}

impl crate::window::App for Application {
    fn ui(&mut self, ui: &mut egui::Ui) {
        self.browser.poll();
        let split_y = ui.available_rect_before_wrap().center().y;
        let status = &self.browser.status;
        egui::Panel::bottom("brahmin_status")
            .resizable(false)
            .show(ui, |ui| {
                presentation::gui_downloader_herd(ui, &mut self.herd);
                ui.label(if status.is_empty() { "Ready" } else { status });
            });

        if self.browser.busy() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            if ui.ctx().input(|input| input.viewport().close_requested()) {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }

        presentation::gui_brand(ui, &self.logo, "Downloader");
        presentation::gui_navigation(
            ui,
            &mut self.screen,
            "Catalog",
            !self.browser.busy(),
            || self.browser.settings(),
        );
        match &mut self.screen {
            Screen::Settings(form) => {
                if form.gui(ui) && self.browser.apply_settings(form) {
                    self.screen = Screen::Main;
                }
                return;
            }
            Screen::Errors => {
                self.browser.errors.gui(ui);
                return;
            }
            Screen::Help => {
                presentation::gui_help(ui, HELP);
                return;
            }
            Screen::About => {
                presentation::gui_about(ui, &self.browser.about_details());
                return;
            }
            Screen::Main => {}
        }
        let panel_height = ui.available_rect_before_wrap().bottom() - split_y;
        if panel_height >= 24.0 {
            egui::Panel::bottom("live_errors")
                .resizable(false)
                .exact_size(panel_height)
                .show(ui, |ui| {
                    self.browser.errors.gui_panel(ui, "Status and errors")
                });
        }
        ui.add_enabled_ui(!self.browser.busy(), |ui| {
            let apps = format!("Apps · {}", self.browser.apps().len());
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.browser.tab, Tab::Mods, "Mods");
                ui.selectable_value(&mut self.browser.tab, Tab::Apps, apps);
            });
        });
        if self.browser.tab == Tab::Apps {
            self.apps(ui);
            return;
        }
        ui.add_enabled_ui(!self.browser.busy(), |ui| {
            if let Some(catalog) = &self.browser.catalog {
                let mut preset = self.browser.preset;
                ui.horizontal(|ui| {
                    let label = ui.label("Preset");
                    egui::ComboBox::from_id_salt("catalog_preset")
                        .selected_text(
                            self.browser
                                .active_preset()
                                .map_or("All mods", |entry| entry.label.as_str()),
                        )
                        .show_ui(ui, |ui| {
                            for (index, entry) in catalog.presets.iter().enumerate() {
                                ui.selectable_value(&mut preset, index, &entry.label);
                            }
                        })
                        .response
                        .labelled_by(label.id);
                    ui.label(format!("{} mods", self.browser.visible.len()));
                });
                if preset != self.browser.preset {
                    self.browser.select_preset(preset);
                }
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button("Refresh catalog").clicked() && !self.browser.refresh() {
                    self.screen = self.browser.settings();
                }
                if ui
                    .add_enabled(
                        self.browser.selected_mod().is_some(),
                        egui::Button::new("Install or update selected mod"),
                    )
                    .clicked()
                {
                    self.browser.install(&mut self.screen);
                }
                let installed = self.browser.selected_mod().is_some_and(|entry| {
                    self.browser.install_state(entry) != InstallState::NotInstalled
                });
                if ui
                    .add_enabled(installed, egui::Button::new("Uninstall selected mod…"))
                    .clicked()
                {
                    self.browser.request_uninstall_selected(&mut self.screen);
                }
                if ui.button("Clear kept downloads…").clicked() {
                    self.browser.request_clear_kept(&mut self.screen);
                }
            });
            ui.horizontal_wrapped(|ui| {
                let queued = self
                    .browser
                    .selected_mod()
                    .is_some_and(|entry| self.browser.queued(entry));
                let toggle = if queued {
                    "Remove from queue"
                } else {
                    "Add to queue"
                };
                if ui
                    .add_enabled(
                        self.browser.selected_mod().is_some(),
                        egui::Button::new(toggle),
                    )
                    .clicked()
                {
                    self.browser.toggle_queued(&mut self.screen);
                }
                if ui
                    .add_enabled(
                        self.browser.catalog.is_some(),
                        egui::Button::new("Queue missing and outdated"),
                    )
                    .on_hover_text(
                        "Queues every mod in this preset that isn't installed or has an update",
                    )
                    .clicked()
                {
                    self.browser.queue_preset(&mut self.screen);
                }
                let has_queue = !self.browser.queue.is_empty();
                if ui
                    .add_enabled(has_queue, egui::Button::new("Download queue"))
                    .clicked()
                {
                    self.browser.download_queue(&mut self.screen);
                }
                if ui
                    .add_enabled(has_queue, egui::Button::new("Empty queue"))
                    .clicked()
                {
                    self.browser.empty_queue(&mut self.screen);
                }
                ui.label(self.browser.queue_summary());
            });
            if let Some(question) = self.browser.confirm_question() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(question);
                    if ui.button("Confirm").clicked() {
                        self.browser.accept_confirm();
                    }
                    if ui.button("Cancel").clicked() {
                        self.browser.cancel_confirm();
                    }
                });
            }
            let unpublished = self.browser.unpublished();
            if !unpublished.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!(
                        "Installed but no longer published: {}",
                        unpublished.join(", ")
                    ));
                    if ui.button("Remove unpublished mods…").clicked() {
                        self.browser.request_remove_unpublished(&mut self.screen);
                    }
                });
            }
        });
        if self.browser.downloading() && ui.button("Cancel download").clicked() {
            self.browser.cancel_download();
        }
        if let Some(entry) = self.browser.selected_mod() {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{} files", entry.files.len()));
                if let Some(url) = &entry.nexus_url {
                    if url.starts_with("https://www.nexusmods.com/")
                        || url.starts_with("https://nexusmods.com/")
                    {
                        ui.hyperlink_to("Nexus Mods", url);
                    } else {
                        ui.label(url);
                    }
                }
            });
            if !entry.requires.is_empty() {
                ui.label(format!("Prerequisites: {:?}", entry.requires));
            }
        }
        presentation::gui_heading(ui, format!("Mod catalog · {}", self.browser.visible.len()));
        if !self.browser.busy() && self.browser.catalog.is_none() {
            ui.label(&self.browser.status);
        }
        if self.browser.catalog.is_some() {
            let mut selected = self.browser.selected;
            if self.browser.visible.is_empty() {
                ui.label("No mods in this preset.");
            }
            let preset = self.browser.active_preset().map(|preset| &preset.id);
            egui::ScrollArea::vertical()
                .id_salt(("preset_mods", preset))
                .show(ui, |ui| {
                    for (index, entry) in self.browser.visible_mods().enumerate() {
                        ui.selectable_value(&mut selected, index, self.browser.mod_label(entry));
                    }
                });
            self.browser.selected = selected;
        }
    }
}

impl Application {
    /// Draws the Apps tab.
    fn apps(&mut self, ui: &mut egui::Ui) {
        ui.add_enabled_ui(!self.browser.busy(), |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Refresh catalog").clicked() && !self.browser.refresh() {
                    self.screen = self.browser.settings();
                }
                let available = self
                    .browser
                    .selected_app()
                    .is_some_and(|app| app.build(Platform::current()).is_some());
                if ui
                    .add_enabled(available, egui::Button::new("Download selected app"))
                    .clicked()
                {
                    self.browser.install_app();
                }
            });
        });
        if self.browser.downloading() && ui.button("Cancel download").clicked() {
            self.browser.cancel_download();
        }
        ui.label(format!("Apps folder: {}", self.browser.apps_folder()));
        if let Some(app) = self.browser.selected_app() {
            ui.horizontal_wrapped(|ui| {
                if let Some(build) = app.build(Platform::current()) {
                    ui.label(format!(
                        "{} · {}",
                        build.filename,
                        format_bytes(build.size_bytes)
                    ));
                }
                if let Some(url) = &app.url {
                    if url.starts_with("https://") {
                        ui.hyperlink_to("Project page", url);
                    } else {
                        ui.label(url);
                    }
                }
            });
        }
        presentation::gui_heading(ui, format!("Apps · {}", self.browser.apps().len()));
        if self.browser.catalog.is_none() {
            ui.label("Add the folder Viewer link in Settings to see the apps.");
        } else if self.browser.apps().is_empty() {
            ui.label("The publisher shares no apps yet.");
        }
        let mut selected = self.browser.app_selected;
        egui::ScrollArea::vertical()
            .id_salt("catalog_apps")
            .show(ui, |ui| {
                for (index, app) in self.browser.apps().iter().enumerate() {
                    ui.selectable_value(&mut selected, index, self.browser.app_label(app));
                }
            });
        self.browser.app_selected = selected;
    }
}
