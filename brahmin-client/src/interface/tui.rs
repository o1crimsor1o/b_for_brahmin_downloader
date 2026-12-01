use std::{path::PathBuf, time::Duration};

use anyhow::Result;
use brahmin_core::{
    presentation::{self, Herd},
    startup,
};
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::{
    layout::{Constraint, Layout},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, List, ListState, Paragraph, Wrap},
};

use super::{Browser, Connection};

pub fn run(root: Option<PathBuf>) -> Result<()> {
    let mut browser = Browser::new();
    let connection = Connection {
        link: std::env::var("BRAHMIN_SHARE_URL").unwrap_or_default(),
        password: std::env::var("BRAHMIN_SHARE_PASSWORD").ok(),
    };
    if connection.link.is_empty() {
        browser.status = "Set BRAHMIN_SHARE_URL and relaunch to load the catalog.".into();
    } else {
        browser.load(connection.clone());
    }
    let mut list = ListState::default();
    let mut about = false;
    let herd = Herd::new();
    ratatui::run(|terminal| -> Result<()> {
        loop {
            browser.poll();
            list.select(browser.selected_mod().map(|_| browser.selected));
            terminal.draw(|frame| {
                let [banner, files, controls, status] = Layout::vertical([
                    Constraint::Length(3),
                    Constraint::Min(0),
                    Constraint::Length(4),
                    Constraint::Length(3),
                ])
                .areas(frame.area());
                let (r, g, b) = startup::CLASSIC_ACCENT;
                let accent = Color::Rgb(r, g, b);
                let logo = startup::terminal_logo()
                    .into_iter()
                    .enumerate()
                    .map(|(index, pixels)| {
                        let mut spans: Vec<_> = pixels
                            .into_iter()
                            .map(|pixel| match pixel {
                                Some((r, g, b)) => {
                                    Span::styled(" ", Style::new().bg(Color::Rgb(r, g, b)))
                                }
                                None => Span::raw(" "),
                            })
                            .collect();
                        if index == 1 {
                            spans.push(Span::raw("  B-for-Brahmin • Downloader"));
                        }
                        Line::from(spans)
                    })
                    .collect::<Vec<_>>();
                frame.render_widget(Paragraph::new(logo).style(Style::new().fg(accent)), banner);
                let activity = if browser.status.is_empty() {
                    "Ready"
                } else {
                    &browser.status
                };
                frame.render_widget(
                    presentation::tui_status(&herd, activity, status.width),
                    status,
                );
                if about {
                    let root = root.as_deref().unwrap_or_else(|| std::path::Path::new(""));
                    frame.render_widget(
                        Paragraph::new(presentation::tui_about(&browser.about_details(root)))
                            .block(Block::bordered().title("About"))
                            .wrap(Wrap { trim: true }),
                        files,
                    );
                    frame.render_widget(Paragraph::new("V / Esc Back"), controls);
                    return;
                }
                let items = browser
                    .catalog
                    .iter()
                    .flat_map(|catalog| &catalog.mods)
                    .map(|entry| format!("{:?}  {:?}", entry.name, entry.version));
                frame.render_stateful_widget(
                    List::new(items)
                        .highlight_style(Style::new().fg(Color::Black).bg(accent))
                        .block(Block::bordered().title("Mod catalog")),
                    files,
                    &mut list,
                );
                let requirements = browser
                    .selected_mod()
                    .filter(|entry| !entry.requires.is_empty())
                    .map(|entry| format!("Prerequisites: {:?}\n", entry.requires))
                    .unwrap_or_default();
                let status_text = format!(
                    "{}\n{}Enter Download    R Reload    V About    Q Quit",
                    root.as_deref().map_or_else(
                        || "B-for-Brahmin library was not detected. Relaunch with --mods-dir."
                            .into(),
                        |path| presentation::terminal_text(&path.display().to_string()),
                    ),
                    requirements
                );
                frame.render_widget(
                    Paragraph::new(status_text).wrap(Wrap { trim: true }),
                    controls,
                );
            })?;
            if !event::poll(Duration::from_millis(100))? {
                continue;
            }
            let Event::Key(key) = event::read()? else {
                continue;
            };
            if key.kind != KeyEventKind::Press || browser.busy() {
                continue;
            }
            if about {
                if matches!(key.code, KeyCode::Esc | KeyCode::Char('v' | 'V')) {
                    about = false;
                }
                continue;
            }
            match key.code {
                KeyCode::Char('v' | 'V') => about = true,
                KeyCode::Esc | KeyCode::Char('q') => return Ok(()),
                KeyCode::Char('r') if !connection.link.is_empty() => {
                    browser.load(connection.clone())
                }
                KeyCode::Enter => {
                    if let Some(root) = &root {
                        browser.install(root.clone());
                    }
                }
                KeyCode::Up => browser.selected = browser.selected.saturating_sub(1),
                KeyCode::Down => {
                    if let Some(catalog) = &browser.catalog {
                        browser.selected =
                            (browser.selected + 1).min(catalog.mods.len().saturating_sub(1));
                    }
                }
                _ => {}
            }
        }
    })
}
