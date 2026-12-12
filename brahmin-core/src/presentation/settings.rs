//! The Settings form, Error log, Help, and navigation bar used by both apps.
//!
//! Settings live in memory only. Nothing here writes the Viewer link or password to disk.

use std::{collections::VecDeque, time::SystemTime};

use crate::share_settings::{ShareAccess, VIEWER_LINK_HELP};

/// Tells users where to fix a missing or invalid Viewer link.
pub const SETTINGS_LOCATION: &str = "Open Settings → Proton Drive Viewer link.";
/// Explains how long Settings changes last.
pub const SESSION_HELP: &str = "Changes apply until you close the app.";

/// The view that fills the app window.
#[derive(Default)]
pub enum Screen {
    /// The app's own main view.
    #[default]
    Main,
    /// Settings, with a draft that is discarded unless applied.
    Settings(SettingsForm),
    /// Errors from this session.
    Errors,
    /// The walkthrough.
    Help,
    /// Version and build details.
    About,
}

/// An unapplied draft of the Settings fields.
pub struct SettingsForm {
    /// Draft Viewer link and password.
    pub access: ShareAccess,
    /// Draft folder. Its meaning is set by the app.
    pub directory: String,
    /// Label of the folder field.
    label: &'static str,
    /// Explanation under the folder field.
    help: &'static str,
    /// Whether the Viewer link is shown instead of masked.
    show_viewer_link: bool,
}

impl SettingsForm {
    /// Creates a draft from the current settings, with the Viewer link masked.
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

    /// Shows the Viewer link as plain text, so the user can check what was pasted.
    pub fn show_viewer_link(mut self) -> Self {
        self.show_viewer_link = true;
        self
    }

    /// Trims and checks the draft's Viewer link.
    ///
    /// # Errors
    ///
    /// Fails when the link is missing or malformed.
    pub fn validate(&mut self) -> anyhow::Result<()> {
        self.access.link = self.access.link.trim().to_owned();
        self.access.validate(SETTINGS_LOCATION)
    }
}

/// The latest errors from this session, newest first. Entries are redacted before they are stored.
#[derive(Default)]
pub struct ErrorLog {
    /// Up to 30 formatted entries.
    entries: VecDeque<String>,
}

impl ErrorLog {
    /// Adds an error and returns a redacted one-line summary for the status bar. `access` holds the
    /// secrets to hide.
    pub fn record(
        &mut self,
        operation: &str,
        error: &anyhow::Error,
        access: &ShareAccess,
    ) -> String {
        let detail = access.redact(&format!("{error:#}"));
        // One remote error can be very long. Cap it so the log stays readable.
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

    /// Returns the whole log as text.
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

    /// Draws the log as a full view.
    #[cfg(feature = "gui")]
    pub fn gui(&self, ui: &mut egui::Ui) {
        self.gui_panel(ui, "Error log");
    }

    /// Draws the log under a custom title, which also identifies its scroll area.
    #[cfg(feature = "gui")]
    pub fn gui_panel(&self, ui: &mut egui::Ui, title: &'static str) {
        super::gui_heading(ui, title);
        egui::ScrollArea::vertical().id_salt(title).show(ui, |ui| {
            ui.add(egui::Label::new(self.text()).selectable(true));
        });
    }
}

/// Draws help as titled sections.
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

/// Returns a single-line text field in the size used by both apps.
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
    ///
    /// Draws the form.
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

/// Draws the navigation bar and switches `screen` on a click.
///
/// `main` labels the app's own view. `open_settings` builds a fresh draft and is called only when
/// Settings is not already open, so a click never discards edits.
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
