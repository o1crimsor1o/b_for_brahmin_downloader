use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use eframe::egui;
use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Rect},
    style::Style,
    widgets::{Block, Clear, List, ListState, Paragraph, Wrap},
};

use crate::{extra, store};

struct Sharing {
    catalog: PathBuf,
    root: PathBuf,
    mods: Vec<String>,
    picker: Option<Picker>,
    status: String,
}

struct Picker {
    files: Vec<String>,
    selected: BTreeSet<String>,
    cursor: ListState,
    status: String,
}

impl Sharing {
    fn open(catalog: &Path, mods_root: &Path) -> Result<Self> {
        let state = store::load_or_create_catalog(catalog)?;
        let mods = state
            .mods
            .values()
            .map(|entry| {
                format!(
                    "{}  {}",
                    if entry.shared { "Shared" } else { "Private" },
                    entry.name
                )
            })
            .collect();
        Ok(Self {
            catalog: catalog.to_owned(),
            root: extra::root(mods_root),
            mods,
            picker: None,
            status: format!("{} extra files selected", state.extra_files.len()),
        })
    }

    fn open_picker(&mut self) -> Result<()> {
        let selected: BTreeSet<_> = store::load_or_create_catalog(&self.catalog)?
            .extra_files
            .into_keys()
            .collect();
        let (mut files, status) = match extra::browse(&self.root) {
            Ok(files) => (files, String::new()),
            Err(error) => (Vec::new(), format!("{error:#}")),
        };
        files.extend(selected.iter().cloned());
        files.sort();
        files.dedup();
        let cursor = ListState::default().with_selected((!files.is_empty()).then_some(0));
        self.picker = Some(Picker {
            files,
            selected,
            cursor,
            status,
        });
        Ok(())
    }

    fn save(&mut self) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        match extra::save_selection(&self.catalog, &self.root, &picker.selected) {
            Ok(()) => {
                self.status = format!("{} extra files selected", picker.selected.len());
                self.picker = None;
            }
            Err(error) => picker.status = format!("{error:#}"),
        }
    }
}

pub fn tui(catalog: &Path, mods_root: &Path) -> Result<()> {
    let mut app = Sharing::open(catalog, mods_root)?;
    ratatui::run(|terminal| -> Result<()> {
        loop {
            terminal.draw(|frame| draw(frame, &mut app))?;
            let Event::Key(key) = event::read()? else {
                continue;
            };
            if key.kind != KeyEventKind::Press {
                continue;
            }
            if let Some(picker) = &mut app.picker {
                match key.code {
                    KeyCode::Esc => app.picker = None,
                    KeyCode::Enter => app.save(),
                    KeyCode::Up => {
                        if !picker.files.is_empty() {
                            picker.cursor.select_previous();
                        }
                    }
                    KeyCode::Down => {
                        if let Some(index) = picker.cursor.selected() {
                            picker
                                .cursor
                                .select(Some((index + 1).min(picker.files.len() - 1)));
                        }
                    }
                    KeyCode::Char(' ') => {
                        if let Some(file) = picker
                            .cursor
                            .selected()
                            .and_then(|index| picker.files.get(index))
                            && !picker.selected.remove(file)
                        {
                            picker.selected.insert(file.clone());
                        }
                    }
                    _ => {}
                }
            } else {
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
                    KeyCode::Char('e') => {
                        if let Err(error) = app.open_picker() {
                            app.status = format!("{error:#}");
                        }
                    }
                    _ => {}
                }
            }
        }
    })
}

fn draw(frame: &mut Frame<'_>, app: &mut Sharing) {
    let [list, footer] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(2)]).areas(frame.area());
    frame.render_widget(
        List::new(app.mods.iter().map(String::as_str))
            .block(Block::bordered().title("Mods Sharing")),
        list,
    );
    frame.render_widget(
        Paragraph::new(format!("{}\nE Extra Files    Q Quit", app.status)),
        footer,
    );
    if let Some(picker) = &mut app.picker {
        let [area] = Layout::vertical([Constraint::Percentage(86)])
            .flex(Flex::Center)
            .areas(frame.area());
        let [area] = Layout::horizontal([Constraint::Percentage(86)])
            .flex(Flex::Center)
            .areas(area);
        popup(frame, area, &app.root, picker);
    }
}

fn popup(frame: &mut Frame<'_>, area: Rect, root: &Path, picker: &mut Picker) {
    frame.render_widget(Clear, area);
    let pane = Block::bordered().title("Extra Files");
    let [directory, files, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(3),
    ])
    .areas(pane.inner(area));
    frame.render_widget(pane, area);
    frame.render_widget(Paragraph::new(root.display().to_string()), directory);
    let rows = picker.files.iter().map(|file| {
        format!(
            "[{}] {file}",
            if picker.selected.contains(file) {
                "x"
            } else {
                " "
            }
        )
    });
    frame.render_stateful_widget(
        List::new(rows).highlight_style(Style::new().reversed()),
        files,
        &mut picker.cursor,
    );
    frame.render_widget(
        Paragraph::new(format!(
            "Space Toggle    Enter Save    Esc Cancel\n{}",
            picker.status
        ))
        .wrap(Wrap { trim: true }),
        footer,
    );
}

pub fn gui(catalog: &Path, mods_root: &Path) -> Result<()> {
    let app = Sharing::open(catalog, mods_root)?;
    eframe::run_native(
        "B-for-Brahmin Admin",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([720.0, 520.0]),
            ..Default::default()
        },
        Box::new(move |_| Ok(Box::new(app))),
    )
    .map_err(|error| anyhow::anyhow!("opening desktop GUI: {error}"))
}

impl eframe::App for Sharing {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        ui.heading("Mods Sharing");
        if ui.button("Extra Files…").clicked()
            && let Err(error) = self.open_picker()
        {
            self.status = format!("{error:#}");
        }
        ui.label(&self.status);
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            for entry in &self.mods {
                ui.label(entry);
            }
        });

        let mut open = true;
        let mut save = false;
        let mut cancel = false;
        if let Some(picker) = &mut self.picker {
            egui::Window::new("Extra Files")
                .open(&mut open)
                .default_width(520.0)
                .show(ui.ctx(), |ui| {
                    ui.label(self.root.display().to_string());
                    if !picker.status.is_empty() {
                        ui.label(&picker.status);
                    }
                    egui::ScrollArea::vertical()
                        .max_height(300.0)
                        .show(ui, |ui| {
                            for file in &picker.files {
                                let mut checked = picker.selected.contains(file);
                                if ui.checkbox(&mut checked, file).changed() {
                                    if checked {
                                        picker.selected.insert(file.clone());
                                    } else {
                                        picker.selected.remove(file);
                                    }
                                }
                            }
                        });
                    ui.horizontal(|ui| {
                        save = ui.button("Save selection").clicked();
                        cancel = ui.button("Cancel").clicked();
                    });
                });
        }
        if save {
            self.save();
        } else if cancel || !open {
            self.picker = None;
        }
    }
}
