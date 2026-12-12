//! The preset editor.
//!
//! Edits collect in a [`Draft`] and reach the private catalog only when a publish succeeds. The
//! draft remembers the presets it started from, so it can refuse to overwrite changes made
//! elsewhere.

use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use brahmin_core::catalog::{AdminCatalog, ModList};

/// Preset edits that are not saved yet.
#[derive(Clone)]
pub struct Draft {
    /// Presets as they were when the draft began.
    original: BTreeMap<String, ModList>,
    /// Presets with the edits applied.
    lists: BTreeMap<String, ModList>,
}

impl Draft {
    /// Starts a draft from the catalog's saved presets.
    pub fn new(catalog: &AdminCatalog) -> Self {
        Self {
            original: catalog.mod_lists.clone(),
            lists: catalog.mod_lists.clone(),
        }
    }

    /// Returns the edited presets by ID.
    pub fn lists(&self) -> &BTreeMap<String, ModList> {
        &self.lists
    }

    /// Describes each edit, paired with the ID of its preset.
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

    /// Puts one preset back to its saved state.
    fn undo(&mut self, id: &str) {
        if let Some(original) = self.original.get(id) {
            self.lists.insert(id.to_owned(), original.clone());
        } else {
            self.lists.remove(id);
        }
    }

    /// Returns whether anything was edited.
    pub fn pending(&self) -> bool {
        self.original != self.lists
    }

    /// Writes the edits to a catalog in memory.
    ///
    /// # Errors
    ///
    /// Fails when the catalog's presets differ from those the draft began with, or an edited preset
    /// is invalid.
    pub fn apply(&self, catalog: &mut AdminCatalog) -> Result<()> {
        ensure!(
            catalog.mod_lists == self.original,
            "Preset lists changed on disk. Discard the draft and reopen Presets before retrying."
        );
        catalog.mod_lists.clone_from(&self.lists);
        catalog.validate_mod_lists()
    }

    /// Adds an empty preset and returns its ID, which is made from the name. A number is added when
    /// the ID is taken or is the reserved `all`.
    ///
    /// # Errors
    ///
    /// Fails when the name is blank.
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

    /// Changes a preset's name. Its ID stays the same.
    ///
    /// # Errors
    ///
    /// Fails when the name is blank or the preset does not exist.
    pub fn rename(&mut self, id: &str, name: &str) -> Result<()> {
        let name = name.trim();
        ensure!(!name.is_empty(), "Enter a preset name.");
        self.lists
            .get_mut(id)
            .context("Select a preset to rename.")?
            .name = name.into();
        Ok(())
    }

    /// Removes a preset.
    pub fn delete(&mut self, id: &str) {
        self.lists.remove(id);
    }

    /// Removes a mod from a preset, or adds it at the end. Does nothing when the preset does not
    /// exist.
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

/// State of the Presets screen.
#[derive(Clone, Default)]
pub struct Editor {
    /// Current edits. `None` until the screen is opened.
    draft: Option<Draft>,
    /// Position of the selected preset, in ID order.
    selected: usize,
    /// Contents of the name field.
    name: String,
}

impl Editor {
    /// Starts a draft unless one is already open.
    pub fn open(&mut self, catalog: &AdminCatalog) {
        self.draft.get_or_insert_with(|| Draft::new(catalog));
    }

    /// Returns the draft when it has unsaved edits.
    pub fn pending(&self) -> Option<&Draft> {
        self.draft.as_ref().filter(|draft| draft.pending())
    }

    /// Moves the pending edits onto an updated catalog, for example before an import is saved.
    ///
    /// # Errors
    ///
    /// Fails when the catalog changed a preset that also has pending edits. The draft is then kept
    /// as it was.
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

    /// Drops all edits and starts again from the catalog.
    pub fn discard(&mut self, catalog: &AdminCatalog) {
        *self = Self::default();
        self.open(catalog);
    }

    /// Returns the selected preset's ID.
    fn id(&self) -> Option<String> {
        self.draft
            .as_ref()?
            .lists()
            .keys()
            .nth(self.selected)
            .cloned()
    }

    /// Adds a preset named in the name field and selects it.
    ///
    /// # Errors
    ///
    /// Fails when the screen is not open or the name is blank.
    fn add(&mut self) -> Result<()> {
        let draft = self.draft.as_mut().context("Open Presets first.")?;
        let id = draft.add(&self.name)?;
        self.selected = draft.lists().keys().position(|key| key == &id).unwrap_or(0);
        self.name.clear();
        Ok(())
    }

    /// Renames the selected preset to the text in the name field.
    ///
    /// # Errors
    ///
    /// Fails when no preset is selected or the name is blank.
    fn rename(&mut self) -> Result<()> {
        let id = self.id().context("Select a preset to rename.")?;
        if let Some(draft) = &mut self.draft {
            draft.rename(&id, &self.name)?;
        }
        self.name.clear();
        Ok(())
    }

    /// Deletes the selected preset and keeps the selection in range.
    fn delete(&mut self) {
        if let Some(id) = self.id()
            && let Some(draft) = &mut self.draft
        {
            draft.delete(&id);
            self.selected = self.selected.min(draft.lists().len().saturating_sub(1));
            self.name.clear();
        }
    }

    /// Adds or removes a mod in the selected preset.
    fn toggle_mod(&mut self, id: &str) {
        if let Some(preset) = self.id()
            && let Some(draft) = &mut self.draft
        {
            draft.toggle_mod(&preset, id);
        }
    }

    /// Undoes the edits to one preset and keeps the selection in range.
    fn undo(&mut self, id: &str) {
        if let Some(draft) = &mut self.draft {
            draft.undo(id);
            self.selected = self.selected.min(draft.lists().len().saturating_sub(1));
        }
    }

    /// Draws the Presets screen.
    ///
    /// # Errors
    ///
    /// Returns the error from an add or rename chosen in this frame.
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
