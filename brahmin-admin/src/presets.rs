use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use brahmin_core::catalog::{AdminCatalog, ModList};

#[derive(Clone)]
pub struct Draft {
    original: BTreeMap<String, ModList>,
    lists: BTreeMap<String, ModList>,
}

impl Draft {
    pub fn new(catalog: &AdminCatalog) -> Self {
        Self {
            original: catalog.mod_lists.clone(),
            lists: catalog.mod_lists.clone(),
        }
    }

    pub fn lists(&self) -> &BTreeMap<String, ModList> {
        &self.lists
    }

    pub fn changes(&self) -> Vec<(&str, String)> {
        let mut changes = Vec::new();
        for (id, list) in &self.lists {
            let summary = match self.original.get(id) {
                None => format!("Add {}", list.name),
                Some(original) if original == list => continue,
                Some(original)
                    if original.name != list.name && original.mod_ids != list.mod_ids =>
                {
                    format!("Rename {} → {} and update mods", original.name, list.name)
                }
                Some(original) if original.name != list.name => {
                    format!("Rename {} → {}", original.name, list.name)
                }
                Some(_) => format!("Update mods in {}", list.name),
            };
            changes.push((id.as_str(), summary));
        }
        for (id, list) in &self.original {
            if !self.lists.contains_key(id) {
                changes.push((id.as_str(), format!("Delete {}", list.name)));
            }
        }
        changes
    }

    fn undo(&mut self, id: &str) {
        if let Some(original) = self.original.get(id) {
            self.lists.insert(id.to_owned(), original.clone());
        } else {
            self.lists.remove(id);
        }
    }

    pub fn pending(&self) -> bool {
        self.original != self.lists
    }

    pub fn apply(&self, catalog: &mut AdminCatalog) -> Result<()> {
        ensure!(
            catalog.mod_lists == self.original,
            "Preset lists changed on disk. Discard the draft and reopen Presets before retrying."
        );
        catalog.mod_lists.clone_from(&self.lists);
        catalog.validate_mod_lists()
    }

    pub fn add(&mut self, name: &str) -> Result<String> {
        let name = name.trim();
        ensure!(!name.is_empty(), "Enter a preset name.");
        let stem = name
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("-")
            .to_lowercase();
        let mut id = stem.clone();
        let mut suffix = 2;
        while id == "all" || self.lists.contains_key(&id) || self.original.contains_key(&id) {
            id = format!("{stem}-{suffix}");
            suffix += 1;
        }
        self.lists.insert(
            id.clone(),
            ModList {
                name: name.into(),
                description: None,
                mod_ids: Vec::new(),
            },
        );
        Ok(id)
    }

    pub fn rename(&mut self, id: &str, name: &str) -> Result<()> {
        let name = name.trim();
        ensure!(!name.is_empty(), "Enter a preset name.");
        self.lists
            .get_mut(id)
            .context("Select a preset to rename.")?
            .name = name.into();
        Ok(())
    }

    pub fn delete(&mut self, id: &str) {
        self.lists.remove(id);
    }

    pub fn toggle_mod(&mut self, preset: &str, mod_id: &str) {
        let Some(list) = self.lists.get_mut(preset) else {
            return;
        };
        if let Some(index) = list.mod_ids.iter().position(|id| id == mod_id) {
            list.mod_ids.remove(index);
        } else {
            list.mod_ids.push(mod_id.to_owned());
        }
    }
}

#[derive(Clone, Default)]
pub struct Editor {
    draft: Option<Draft>,
    selected: usize,
    name: String,
    #[cfg(feature = "tui")]
    tui: TerminalEditor,
}

impl Editor {
    pub fn open(&mut self, catalog: &AdminCatalog) {
        self.draft.get_or_insert_with(|| Draft::new(catalog));
    }

    pub fn pending(&self) -> Option<&Draft> {
        self.draft.as_ref().filter(|draft| draft.pending())
    }

    pub fn rebase(&mut self, catalog: &AdminCatalog) -> Result<()> {
        let Some(draft) = self.pending() else {
            self.discard(catalog);
            return Ok(());
        };
        let mut rebased = Draft::new(catalog);
        for (id, _) in draft.changes() {
            let current = catalog.mod_lists.get(id);
            let edited = draft.lists.get(id);
            ensure!(
                current == draft.original.get(id) || current == edited,
                "The import changes a preset with pending edits. Publish or undo those edits before applying."
            );
            if let Some(list) = edited {
                rebased.lists.insert(id.to_owned(), list.clone());
            } else {
                rebased.lists.remove(id);
            }
        }
        let mut updated = catalog.clone();
        rebased.apply(&mut updated)?;
        self.draft = Some(rebased);
        Ok(())
    }

    pub fn discard(&mut self, catalog: &AdminCatalog) {
        *self = Self::default();
        self.open(catalog);
    }

    fn id(&self) -> Option<String> {
        self.draft
            .as_ref()?
            .lists()
            .keys()
            .nth(self.selected)
            .cloned()
    }

    fn add(&mut self) -> Result<()> {
        let draft = self.draft.as_mut().context("Open Presets first.")?;
        let id = draft.add(&self.name)?;
        self.selected = draft.lists().keys().position(|key| key == &id).unwrap_or(0);
        self.name.clear();
        Ok(())
    }

    fn rename(&mut self) -> Result<()> {
        let id = self.id().context("Select a preset to rename.")?;
        if let Some(draft) = &mut self.draft {
            draft.rename(&id, &self.name)?;
        }
        self.name.clear();
        Ok(())
    }

    fn delete(&mut self) {
        if let Some(id) = self.id()
            && let Some(draft) = &mut self.draft
        {
            draft.delete(&id);
            self.selected = self.selected.min(draft.lists().len().saturating_sub(1));
            self.name.clear();
        }
    }

    fn toggle_mod(&mut self, id: &str) {
        if let Some(preset) = self.id()
            && let Some(draft) = &mut self.draft
        {
            draft.toggle_mod(&preset, id);
        }
    }

    fn undo(&mut self, id: &str) {
        if let Some(draft) = &mut self.draft {
            draft.undo(id);
            self.selected = self.selected.min(draft.lists().len().saturating_sub(1));
        }
    }

    #[cfg(feature = "gui")]
    pub fn gui(&mut self, ui: &mut eframe::egui::Ui, catalog: &AdminCatalog) -> Result<()> {
        use eframe::egui;
        brahmin_core::presentation::gui_heading(ui, "Presets");
        let mut selected = self.selected;
        let id = self.id();
        let draft = self.draft.as_ref().context("Open Presets first.")?;
        let list = id.as_ref().and_then(|id| draft.lists().get(id));
        ui.horizontal_wrapped(|ui| {
            ui.label("Edit preset");
            egui::ComboBox::from_id_salt("publisher_preset")
                .selected_text(list.map_or("Choose a preset", |list| list.name.as_str()))
                .show_ui(ui, |ui| {
                    for (index, list) in draft.lists().values().enumerate() {
                        ui.selectable_value(&mut selected, index, &list.name);
                    }
                });
        });
        self.selected = selected;
        let mut result = Ok(());
        ui.horizontal_wrapped(|ui| {
            let label = ui.label("Preset name");
            ui.add(
                brahmin_core::presentation::gui_text_input(&mut self.name)
                    .desired_width(ui.available_width().min(320.0)),
            )
            .labelled_by(label.id);
            if ui
                .add_enabled(
                    !self.name.trim().is_empty(),
                    egui::Button::new("Add preset"),
                )
                .clicked()
            {
                result = self.add();
            }
            if ui
                .add_enabled(
                    self.id().is_some() && !self.name.trim().is_empty(),
                    egui::Button::new("Rename preset"),
                )
                .clicked()
            {
                result = self.rename();
            }
            if ui
                .add_enabled(
                    self.id().is_some(),
                    egui::Button::new("Queue preset deletion"),
                )
                .clicked()
            {
                self.delete();
            }
        });
        result?;

        let changes = self.pending().map(Draft::changes).unwrap_or_default();
        let changes: Vec<_> = changes
            .into_iter()
            .map(|(id, label)| (id.to_owned(), label))
            .collect();
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{} pending changes", changes.len()));
            if ui
                .add_enabled(
                    !changes.is_empty(),
                    egui::Button::new("Discard all preset changes"),
                )
                .clicked()
            {
                self.discard(catalog);
            }
        });
        egui::ScrollArea::vertical()
            .id_salt("publisher_preset_content")
            .show(ui, |ui| {
                if !changes.is_empty() {
                    ui.collapsing("Review pending changes", |ui| {
                        for (id, change) in changes {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(change);
                                if ui.push_id(&id, |ui| ui.button("Undo")).inner.clicked() {
                                    self.undo(&id);
                                }
                            });
                        }
                    });
                }
                let Some(id) = self.id() else {
                    ui.label("Add a preset to select its mods.");
                    return;
                };
                brahmin_core::presentation::gui_heading(ui, "Preset mods");
                let list = &self.draft.as_ref().expect("open editor").lists()[&id];
                let mut toggled = None;
                for (mod_id, entry) in &catalog.mods {
                    let order = list.mod_ids.iter().position(|member| member == mod_id);
                    let mut checked = order.is_some();
                    let sharing = if entry.shared && entry.files.values().any(|file| file.upload) {
                        ""
                    } else {
                        " (private or no downloadable files)"
                    };
                    let order = order.map_or_else(String::new, |index| format!("{}. ", index + 1));
                    if ui
                        .checkbox(
                            &mut checked,
                            format!("{order}{} [{mod_id}]{sharing}", entry.name),
                        )
                        .changed()
                    {
                        toggled = Some(mod_id);
                    }
                }
                if let Some(id) = toggled {
                    self.toggle_mod(id);
                }
            });
        Ok(())
    }
}

#[cfg(feature = "tui")]
#[derive(Clone, Default)]
struct TerminalEditor {
    member: usize,
    members_focused: bool,
    name_action: Option<NameAction>,
    reviewing: bool,
    queue: ratatui::widgets::ListState,
    presets: ratatui::widgets::ListState,
    mods: ratatui::widgets::ListState,
}

#[cfg(feature = "tui")]
#[derive(Clone, Copy)]
enum NameAction {
    Add,
    Rename,
}

#[cfg(feature = "tui")]
impl Editor {
    /// Returns true when the editor should close.
    pub fn input(
        &mut self,
        event: crossterm::event::Event,
        catalog: &AdminCatalog,
    ) -> Result<bool> {
        use crossterm::event::{Event, KeyCode, KeyEventKind};
        if let Some(action) = self.tui.name_action {
            match &event {
                Event::Key(key) if key.kind == KeyEventKind::Press && key.code == KeyCode::Esc => {
                    self.tui.name_action = None;
                    self.name.clear();
                }
                Event::Key(key)
                    if key.kind == KeyEventKind::Press && key.code == KeyCode::Enter =>
                {
                    match action {
                        NameAction::Add => self.add()?,
                        NameAction::Rename => self.rename()?,
                    }
                    self.tui.name_action = None;
                }
                _ => brahmin_core::presentation::edit_text(&mut self.name, event),
            }
            return Ok(false);
        }
        let Event::Key(key) = event else {
            return Ok(false);
        };
        if key.kind != KeyEventKind::Press {
            return Ok(false);
        }
        if self.tui.reviewing {
            let changes = self.pending().map(Draft::changes).unwrap_or_default();
            let index = self.tui.queue.selected().unwrap_or(0);
            match key.code {
                KeyCode::Esc | KeyCode::Char('q' | 'Q') => self.tui.reviewing = false,
                KeyCode::Up => self.tui.queue.select(Some(index.saturating_sub(1))),
                KeyCode::Down => self
                    .tui
                    .queue
                    .select(Some((index + 1).min(changes.len().saturating_sub(1)))),
                KeyCode::Char('u' | 'U') => {
                    if let Some((id, _)) = changes.get(index) {
                        let id = (*id).to_owned();
                        self.undo(&id);
                    }
                }
                _ => {}
            }
            return Ok(false);
        }
        let count = self.draft.as_ref().map_or(0, |draft| draft.lists().len());
        match key.code {
            KeyCode::Esc => return Ok(true),
            KeyCode::Tab | KeyCode::BackTab => self.tui.members_focused = !self.tui.members_focused,
            KeyCode::Up if self.tui.members_focused => {
                self.tui.member = self.tui.member.saturating_sub(1)
            }
            KeyCode::Down if self.tui.members_focused => {
                self.tui.member = (self.tui.member + 1).min(catalog.mods.len().saturating_sub(1))
            }
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => self.selected = (self.selected + 1).min(count.saturating_sub(1)),
            KeyCode::Enter | KeyCode::Char(' ') if self.tui.members_focused => {
                if let Some(id) = catalog.mods.keys().nth(self.tui.member) {
                    self.toggle_mod(id);
                }
            }
            KeyCode::Char('a' | 'A') => {
                self.name.clear();
                self.tui.name_action = Some(NameAction::Add);
            }
            KeyCode::Char('n' | 'N') if count > 0 => {
                self.name = self
                    .draft
                    .as_ref()
                    .and_then(|draft| draft.lists().values().nth(self.selected))
                    .map_or_else(String::new, |list| list.name.clone());
                self.tui.name_action = Some(NameAction::Rename);
            }
            KeyCode::Char('d' | 'D') if count > 0 => self.delete(),
            KeyCode::Char('x' | 'X') => self.discard(catalog),
            KeyCode::Char('q' | 'Q') => self.tui.reviewing = true,
            _ => {}
        }
        Ok(false)
    }

    pub fn draw(
        &mut self,
        frame: &mut ratatui::Frame<'_>,
        area: ratatui::layout::Rect,
        catalog: &AdminCatalog,
        accent: ratatui::style::Color,
    ) -> &'static str {
        use brahmin_core::presentation::terminal_text;
        use ratatui::{
            layout::{Constraint, Layout},
            style::Style,
            widgets::{List, Paragraph},
        };
        let Some(draft) = self.draft.as_ref() else {
            return "Esc Back";
        };
        if let Some(action) = self.tui.name_action {
            let [input, _] =
                Layout::vertical([Constraint::Length(3), Constraint::Min(0)]).areas(area);
            let label = match action {
                NameAction::Add => "New preset name",
                NameAction::Rename => "Rename preset",
            };
            frame.render_widget(
                Paragraph::new(terminal_text(&self.name)).block(
                    brahmin_core::presentation::tui_box()
                        .title(label)
                        .border_style(Style::new().fg(accent)),
                ),
                input,
            );
            return "Type or paste    Ctrl+U Clear    Enter Queue    Esc Cancel";
        }
        let changes = draft.changes();
        if self.tui.reviewing {
            let index = self
                .tui
                .queue
                .selected()
                .unwrap_or(0)
                .min(changes.len().saturating_sub(1));
            self.tui
                .queue
                .select((!changes.is_empty()).then_some(index));
            let rows = changes.iter().map(|(_, label)| terminal_text(label));
            frame.render_stateful_widget(
                List::new(rows)
                    .block(
                        brahmin_core::presentation::tui_box()
                            .title(format!("Pending preset changes · {}", changes.len())),
                    )
                    .highlight_style(brahmin_core::presentation::tui_selected()),
                area,
                &mut self.tui.queue,
            );
            return "↑↓ Select change    U Undo    Esc Back";
        }
        let [panes, queue] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(3)]).areas(area);
        let [presets, mods] =
            Layout::horizontal([Constraint::Percentage(38), Constraint::Percentage(62)])
                .areas(panes);
        let style = brahmin_core::presentation::tui_selected();
        let border = |focused| {
            if focused {
                Style::new().fg(accent)
            } else {
                Style::default()
            }
        };
        self.tui
            .presets
            .select((!draft.lists().is_empty()).then_some(self.selected));
        self.tui.member = self.tui.member.min(catalog.mods.len().saturating_sub(1));
        self.tui
            .mods
            .select((!catalog.mods.is_empty()).then_some(self.tui.member));
        frame.render_stateful_widget(
            List::new(draft.lists().values().map(|list| terminal_text(&list.name)))
                .block(
                    brahmin_core::presentation::tui_box()
                        .title("Presets")
                        .border_style(border(!self.tui.members_focused)),
                )
                .highlight_style(style),
            presets,
            &mut self.tui.presets,
        );
        let list = draft.lists().values().nth(self.selected);
        let entries = catalog.mods.iter().map(|(id, entry)| {
            let order = list.and_then(|list| list.mod_ids.iter().position(|member| member == id));
            let marker = order.map_or_else(|| "[ ]".to_owned(), |index| format!("[{}]", index + 1));
            format!(
                "{marker} {} [{}]{}",
                terminal_text(&entry.name),
                terminal_text(id),
                if entry.shared && entry.files.values().any(|file| file.upload) {
                    ""
                } else {
                    " (private or no files)"
                }
            )
        });
        frame.render_stateful_widget(
            List::new(entries)
                .block(
                    brahmin_core::presentation::tui_box()
                        .title("Preset mods")
                        .border_style(border(self.tui.members_focused)),
                )
                .highlight_style(style),
            mods,
            &mut self.tui.mods,
        );
        let summary = changes
            .iter()
            .map(|(_, label)| label.as_str())
            .collect::<Vec<_>>()
            .join(" · ");
        frame.render_widget(
            Paragraph::new(terminal_text(&summary)).block(
                brahmin_core::presentation::tui_box()
                    .title(format!("Pending changes · {}", changes.len())),
            ),
            queue,
        );
        "↑↓ Select    Tab Switch pane    Space Toggle mod\nA Add    N Rename    D Queue deletion    X Discard all    Q Review    Esc Back"
    }
}
