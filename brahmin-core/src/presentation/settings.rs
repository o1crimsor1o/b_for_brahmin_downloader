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
    Help(u16),
    About(u16),
}

pub struct SettingsForm {
    pub access: ShareAccess,
    pub directory: String,
    label: &'static str,
    help: &'static str,
    show_viewer_link: bool,
    #[cfg(feature = "tui")]
    field: usize,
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
            #[cfg(feature = "tui")]
            field: 0,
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
    #[cfg(feature = "tui")]
    scroll: u16,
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
        #[cfg(feature = "tui")]
        {
            self.scroll = 0;
        }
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
        ui.heading(title);
        egui::ScrollArea::vertical().id_salt(title).show(ui, |ui| {
            ui.add(egui::Label::new(self.text()).selectable(true));
        });
    }

    #[cfg(feature = "tui")]
    pub fn scroll(&mut self, down: bool) {
        self.scroll = if down {
            self.scroll.saturating_add(1)
        } else {
            self.scroll.saturating_sub(1)
        };
    }

    #[cfg(feature = "tui")]
    pub fn tui(&mut self, area: ratatui::layout::Rect) -> ratatui::widgets::Paragraph<'static> {
        self.tui_panel(area, "Error log")
    }

    #[cfg(feature = "tui")]
    pub fn tui_panel(
        &mut self,
        area: ratatui::layout::Rect,
        title: &'static str,
    ) -> ratatui::widgets::Paragraph<'static> {
        let text = self
            .text()
            .lines()
            .map(super::terminal_text)
            .collect::<Vec<_>>()
            .join("\n");
        tui_document(title, text, area, &mut self.scroll)
    }
}

#[cfg(feature = "tui")]
pub(super) fn tui_document(
    title: &'static str,
    text: String,
    area: ratatui::layout::Rect,
    scroll: &mut u16,
) -> ratatui::widgets::Paragraph<'static> {
    use ratatui::widgets::{Block, Paragraph, Wrap};
    let block = Block::bordered().title(title);
    let inner = block.inner(area);
    let width = usize::from(inner.width).max(1);
    let lines: usize = text
        .lines()
        .map(|line| line.chars().count().div_ceil((width / 2).max(1)).max(1))
        .sum();
    let max_scroll = lines.saturating_sub(usize::from(inner.height));
    *scroll = (*scroll).min(u16::try_from(max_scroll).unwrap_or(u16::MAX));
    Paragraph::new(text)
        .block(block)
        .wrap(Wrap { trim: true })
        .scroll((*scroll, 0))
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

#[cfg(feature = "tui")]
pub fn tui_help(
    sections: &[(&str, &str)],
    area: ratatui::layout::Rect,
    scroll: &mut u16,
) -> ratatui::widgets::Paragraph<'static> {
    let text = sections
        .iter()
        .map(|(title, instruction)| format!("{title}\n{instruction}"))
        .collect::<Vec<_>>()
        .join("\n\n");
    tui_document("Help", text, area, scroll)
}

#[cfg(feature = "tui")]
pub fn document_key(scroll: &mut u16, key: crossterm::event::KeyCode, back: char) -> bool {
    use crossterm::event::KeyCode;
    match key {
        KeyCode::Up => *scroll = scroll.saturating_sub(1),
        KeyCode::Down => *scroll = scroll.saturating_add(1),
        KeyCode::PageUp => *scroll = scroll.saturating_sub(5),
        KeyCode::PageDown => *scroll = scroll.saturating_add(5),
        KeyCode::Esc => return true,
        KeyCode::Char(ch) if ch.eq_ignore_ascii_case(&back) => return true,
        _ => {}
    }
    false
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
        ui.heading("Settings");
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

#[cfg(feature = "tui")]
impl SettingsForm {
    pub fn tui(&self) -> ratatui::widgets::Paragraph<'static> {
        use ratatui::{
            style::{Color, Style},
            text::Line,
            widgets::{Block, Paragraph, Wrap},
        };
        let masked = |secret: &str, empty: &'static str| {
            if secret.is_empty() {
                empty
            } else {
                "Entered (hidden)"
            }
        };
        let (r, g, b) = crate::startup::CLASSIC_ACCENT;
        let focus = Style::new().fg(Color::Black).bg(Color::Rgb(r, g, b));
        let link = if self.show_viewer_link && !self.access.link.is_empty() {
            super::terminal_text(&self.access.link)
        } else {
            masked(&self.access.link, "Paste the full link here").to_owned()
        };
        let mut lines: Vec<_> = [
            ("Viewer link", link),
            (
                "Share password",
                masked(&self.access.password, "Leave blank unless set separately").to_owned(),
            ),
            (self.label, super::terminal_text(&self.directory)),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (label, value))| {
            let editing = index == self.field;
            let marker = if editing {
                "Editing → "
            } else {
                "          "
            };
            let line = Line::from(format!("{marker}{label}: {value}"));
            if editing { line.style(focus) } else { line }
        })
        .collect();
        lines.extend([
            Line::from(""),
            Line::from("Type or use your terminal's Paste command in the highlighted field."),
            Line::from(VIEWER_LINK_HELP),
            Line::from(self.help),
            Line::from(SESSION_HELP),
        ]);
        Paragraph::new(lines)
            .block(Block::bordered().title("Settings"))
            .wrap(Wrap { trim: false })
    }

    /// Tab selects a field. Editing appends text, and Ctrl+U clears the current value.
    pub fn input(&mut self, event: crossterm::event::Event) -> bool {
        use crossterm::event::{Event, KeyCode, KeyEventKind};
        let field = match self.field {
            0 => &mut self.access.link,
            1 => &mut self.access.password,
            _ => &mut self.directory,
        };
        let Event::Key(key) = &event else {
            edit_text(field, event);
            return false;
        };
        if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
            return false;
        }
        match key.code {
            KeyCode::Tab | KeyCode::Down => self.field = (self.field + 1) % 3,
            KeyCode::BackTab | KeyCode::Up => self.field = (self.field + 2) % 3,
            KeyCode::Enter => return true,
            _ => edit_text(field, event),
        }
        false
    }
}

#[cfg(feature = "tui")]
pub fn edit_text(field: &mut String, event: crossterm::event::Event) {
    use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
    match event {
        Event::Paste(text) => field.extend(text.chars().filter(|ch| !ch.is_control())),
        Event::Key(key) if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) => {
            match key.code {
                KeyCode::Backspace => {
                    field.pop();
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    field.clear()
                }
                KeyCode::Char(ch)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                        && !ch.is_control() =>
                {
                    field.push(ch)
                }
                _ => {}
            }
        }
        _ => {}
    }
}

#[cfg(feature = "tui")]
pub struct BracketedPaste;

#[cfg(feature = "tui")]
impl BracketedPaste {
    pub fn enable() -> std::io::Result<Self> {
        crossterm::execute!(std::io::stdout(), crossterm::event::EnableBracketedPaste)?;
        Ok(Self)
    }
}

#[cfg(feature = "tui")]
impl Drop for BracketedPaste {
    fn drop(&mut self) {
        let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableBracketedPaste);
    }
}

#[cfg(feature = "tui")]
pub const SETTINGS_KEYS: &str = "Tab Next field    Ctrl+U Clear field    Enter Apply    Esc Back";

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
            .selectable_label(matches!(screen, Screen::Help(_)), "Help")
            .clicked()
            && !matches!(screen, Screen::Help(_))
        {
            *screen = Screen::Help(0);
        }
        if ui
            .selectable_label(matches!(screen, Screen::About(_)), "About")
            .clicked()
        {
            *screen = Screen::About(0);
        }
    });
}
