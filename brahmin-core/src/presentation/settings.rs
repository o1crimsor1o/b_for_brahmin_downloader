use std::{collections::VecDeque, time::SystemTime};

use crate::share_settings::{ShareAccess, VIEWER_LINK_HELP};

pub const SETTINGS_LOCATION: &str = "Open Settings → Proton Drive Viewer link.";
pub const SESSION_HELP: &str = "Changes apply until you close the app.";

#[derive(Default)]
pub enum Screen {
    #[default]
    Main,
    Settings(SettingsForm),
    Errors,
    Help,
    About,
}

pub struct SettingsForm {
    pub access: ShareAccess,
    pub directory: String,
    label: &'static str,
    help: &'static str,
    show_viewer_link: bool,
}

impl SettingsForm {
    pub fn new(
        access: ShareAccess,
        directory: String,
        label: &'static str,
        help: &'static str,
    ) -> Self {
        Self {
            access,
            directory,
            label,
            help,
            show_viewer_link: false,
        }
    }

    pub fn show_viewer_link(mut self) -> Self {
        self.show_viewer_link = true;
        self
    }

    pub fn validate(&mut self) -> anyhow::Result<()> {
        self.access.link = self.access.link.trim().to_owned();
        self.access.validate(SETTINGS_LOCATION)
    }
}

#[derive(Default)]
pub struct ErrorLog {
    entries: VecDeque<String>,
}

impl ErrorLog {
    pub fn record(
        &mut self,
        operation: &str,
        error: &anyhow::Error,
        access: &ShareAccess,
    ) -> String {
        let detail = access.redact(&format!("{error:#}"));
        let detail: String = detail.chars().take(8192).collect();
        let seconds = SystemTime::UNIX_EPOCH
            .elapsed()
            .unwrap_or_default()
            .as_secs();
        if self.entries.len() == 30 {
            self.entries.pop_back();
        }
        self.entries.push_front(format!(
            "{:02}:{:02}:{:02} UTC · {operation}\n{detail}",
            seconds / 3600 % 24,
            seconds / 60 % 60,
            seconds % 60
        ));
        format!("{operation}: {}", access.redact(&error.to_string()))
    }

    fn text(&self) -> String {
        if self.entries.is_empty() {
            return "No errors this session.".to_owned();
        }
        self.entries
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    #[cfg(feature = "gui")]
    pub fn gui(&self, ui: &mut egui::Ui) {
        self.gui_panel(ui, "Error log");
    }

    #[cfg(feature = "gui")]
    pub fn gui_panel(&self, ui: &mut egui::Ui, title: &'static str) {
        super::gui_heading(ui, title);
        egui::ScrollArea::vertical().id_salt(title).show(ui, |ui| {
            ui.add(egui::Label::new(self.text()).selectable(true));
        });
    }
}

#[cfg(feature = "gui")]
pub fn gui_help(ui: &mut egui::Ui, sections: &[(&str, &str)]) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        for (title, instruction) in sections {
            ui.strong(*title);
            ui.label(*instruction);
            ui.add_space(12.0);
        }
    });
}

#[cfg(feature = "gui")]
pub fn gui_text_input(value: &mut String) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(value)
        .font(egui::FontId::proportional(20.0))
        .margin(egui::Margin::symmetric(10, 7))
        .min_size(egui::vec2(0.0, 40.0))
}

#[cfg(feature = "gui")]
impl SettingsForm {
    /// Returns true when the user requests to apply this draft.
    pub fn gui(&mut self, ui: &mut egui::Ui) -> bool {
        super::gui_heading(ui, "Settings");
        ui.label(VIEWER_LINK_HELP);
        ui.label(SESSION_HELP);
        ui.label("Proton Drive Viewer link");
        ui.add(
            gui_text_input(&mut self.access.link)
                .password(!self.show_viewer_link)
                .desired_width(ui.available_width().min(720.0)),
        );
        ui.label("Share password (only if set separately in Proton Drive)");
        ui.add(
            gui_text_input(&mut self.access.password)
                .password(true)
                .desired_width(ui.available_width().min(720.0)),
        );
        ui.label(self.label);
        ui.add(gui_text_input(&mut self.directory).desired_width(ui.available_width().min(720.0)));
        ui.label(self.help);
        ui.button("Apply").clicked()
    }
}

#[cfg(feature = "gui")]
pub fn gui_navigation(
    ui: &mut egui::Ui,
    screen: &mut Screen,
    main: &str,
    settings_enabled: bool,
    open_settings: impl FnOnce() -> Screen,
) {
    ui.horizontal(|ui| {
        if ui
            .selectable_label(matches!(screen, Screen::Main), main)
            .clicked()
        {
            *screen = Screen::Main;
        }
        if ui
            .add_enabled(
                settings_enabled,
                egui::Button::new("Settings").selected(matches!(screen, Screen::Settings(_))),
            )
            .clicked()
            && !matches!(screen, Screen::Settings(_))
        {
            *screen = open_settings();
        }
        if ui
            .selectable_label(matches!(screen, Screen::Errors), "Error log")
            .clicked()
        {
            *screen = Screen::Errors;
        }
        if ui
            .selectable_label(matches!(screen, Screen::Help), "Help")
            .clicked()
            && !matches!(screen, Screen::Help)
        {
            *screen = Screen::Help;
        }
        if ui
            .selectable_label(matches!(screen, Screen::About), "About")
            .clicked()
        {
            *screen = Screen::About;
        }
    });
}
