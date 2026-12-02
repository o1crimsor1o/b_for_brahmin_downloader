use std::{path::PathBuf, time::Duration};

use anyhow::Result;
use brahmin_core::{
    presentation::{self, Herd, Screen},
    startup,
};
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::{
    layout::{Constraint, Layout},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{List, ListState, Paragraph, Wrap},
};

use super::{Browser, HELP, Tab};

pub fn run(root: Option<PathBuf>, apps_dir: Option<PathBuf>) -> Result<()> {
    let mut browser = Browser::new(root, apps_dir);
    let mut list = ListState::default();
    let mut screen = if browser.access.link.is_empty() {
        browser.settings()
    } else {
        Screen::Main
    };
    let herd = Herd::new();
    ratatui::run(|terminal| -> Result<()> {
        let _paste = presentation::BracketedPaste::enable()?;
        loop {
            browser.poll();
            match browser.tab {
                Tab::Mods => list.select(browser.selected_mod().map(|_| browser.selected)),
                Tab::Apps => list.select(browser.selected_app().map(|_| browser.app_selected)),
            }
            terminal.draw(|frame| {
                brahmin_core::presentation::tui_background(frame);
                let [banner, files, controls, errors, status] = Layout::vertical([
                    Constraint::Length(3),
                    Constraint::Min(0),
                    Constraint::Length(8),
                    Constraint::Length(if matches!(screen, Screen::Main) {
                        (frame.area().height / 3).clamp(4, 10)
                    } else {
                        0
                    }),
                    Constraint::Length(3),
                ])
                .areas(frame.area());
                let accent = brahmin_core::presentation::tui_color(brahmin_core::palette::ACCENT);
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
                let back = match &mut screen {
                    Screen::Settings(form) => {
                        frame.render_widget(form.tui(), files);
                        presentation::SETTINGS_KEYS
                    }
                    Screen::Errors => {
                        frame.render_widget(browser.errors.tui(files), files);
                        "↑↓ Scroll    L / Esc Back"
                    }
                    Screen::Help(scroll) => {
                        frame.render_widget(presentation::tui_help(HELP, files, scroll), files);
                        "↑↓ Scroll    H / Esc Back"
                    }
                    Screen::About(scroll) => {
                        frame.render_widget(presentation::tui_about(&browser.about_details(), files, scroll), files);
                        "↑↓ Scroll    V / Esc Back"
                    }
                    Screen::Main => "",
                };
                if !back.is_empty() {
                    frame.render_widget(Paragraph::new(back).wrap(Wrap { trim: true }), controls);
                    return;
                }
                frame.render_widget(
                    browser.errors.tui_panel(errors, "Status and errors · PgUp/PgDn"),
                    errors,
                );
                let files = if browser.tab == Tab::Apps {
                    let [folder, files] =
                        Layout::vertical([Constraint::Length(3), Constraint::Min(1)]).areas(files);
                    frame.render_widget(
                        Paragraph::new(presentation::terminal_text(&browser.apps_folder()))
                            .block(brahmin_core::presentation::tui_box().title("Apps folder · Tab Mods")),
                        folder,
                    );
                    files
                } else if let Some(catalog) = &browser.catalog {
                    let [presets, files] =
                        Layout::vertical([Constraint::Length(3), Constraint::Min(1)]).areas(files);
                    let label = browser.active_preset().map_or_else(
                        || "All mods".to_owned(),
                        |preset| presentation::terminal_text(&preset.label),
                    );
                    let choice = if catalog.presets.len() > 1 {
                        format!("←  {label}  →    ({}/{})", browser.preset + 1, catalog.presets.len())
                    } else {
                        label
                    };
                    frame.render_widget(
                        Paragraph::new(choice)
                            .style(Style::new().fg(accent))
                            .block(brahmin_core::presentation::tui_box().title("Presets · Tab Apps")),
                        presets,
                    );
                    files
                } else {
                    files
                };
                if browser.tab == Tab::Apps {
                    let block = brahmin_core::presentation::tui_box()
                        .title(format!("Apps · {}", browser.apps().len()));
                    if browser.apps().is_empty() {
                        let text = if browser.catalog.is_some() {
                            "The publisher shares no apps yet."
                        } else {
                            "Open Settings to add a Proton Drive Viewer link."
                        };
                        frame.render_widget(Paragraph::new(text).block(block), files);
                    } else {
                        let items = browser
                            .apps()
                            .iter()
                            .map(|app| presentation::terminal_text(&browser.app_label(app)));
                        frame.render_stateful_widget(
                            List::new(items)
                                .highlight_style(brahmin_core::presentation::tui_selected())
                                .block(block),
                            files,
                            &mut list,
                        );
                    }
                    let details = browser.selected_app().map_or_else(String::new, |app| {
                        let build = app.build(brahmin_core::manifest::Platform::current());
                        let mut details = build.map_or_else(String::new, |build| {
                            format!(
                                "{} · {}",
                                presentation::terminal_text(&build.filename),
                                brahmin_core::size::format_bytes(build.size_bytes)
                            )
                        });
                        if let Some(url) = &app.url {
                            details.push_str(&format!("\n{}", presentation::terminal_text(url)));
                        }
                        details
                    });
                    let keys = if browser.downloading() {
                        "C Cancel download\nPgUp/PgDn Scroll status"
                    } else {
                        "Enter Save app    Tab Mods    R Refresh catalog\nS Settings    H Help    L Full error log    V About    Q Quit"
                    };
                    frame.render_widget(
                        Paragraph::new(format!("{keys}\n{details}")).wrap(Wrap { trim: true }),
                        controls,
                    );
                    return;
                }
                let block = brahmin_core::presentation::tui_box().title(format!("Mod catalog · {}", browser.visible.len()));
                if browser.catalog.is_some() && browser.visible.is_empty() {
                    frame.render_widget(Paragraph::new("No mods in this preset.").block(block), files);
                } else {
                    let items = browser.visible_mods()
                        .map(|entry| presentation::terminal_text(&browser.mod_label(entry)));
                    frame.render_stateful_widget(
                        List::new(items)
                            .highlight_style(brahmin_core::presentation::tui_selected())
                            .block(block),
                        files,
                        &mut list,
                    );
                }
                let details = browser.selected_mod().map_or_else(String::new, |entry| {
                    let mut details = format!("{} files", entry.files.len());
                    if !entry.requires.is_empty() {
                        details.push_str(&format!(" · Prerequisites {:?}", entry.requires));
                    }
                    if let Some(url) = &entry.nexus_url {
                        details.push_str(&format!("\nNexus Mods {}", presentation::terminal_text(url)));
                    }
                    details.push('\n');
                    details
                });
                let unpublished = browser.unpublished();
                let details = if unpublished.is_empty() {
                    details
                } else {
                    format!(
                        "{details}Installed but no longer published: {} · X removes them\n",
                        presentation::terminal_text(&unpublished.join(", "))
                    )
                };
                let keys = if browser.confirm.is_some() {
                    "Y Confirm    Any other key Cancel\n"
                } else if browser.downloading() {
                    "C Cancel download (verified files are kept)\nPgUp/PgDn Scroll status"
                } else {
                    "Enter Download    Space Queue    A Queue missing and outdated    D Download queue    E Empty queue\nU Uninstall    X Remove unpublished    Tab Apps    R Refresh catalog    K Clear kept downloads\nS Settings    H Help    L Full error log    V About    Q Quit"
                };
                let status_text = format!(
                    "{keys}\n{}\n{}{details}",
                    browser.queue_summary(),
                    browser.root.as_deref().map_or_else(
                        || "Mods directory is unset. Open Settings to choose a folder.\n".into(),
                        |path| format!("{}\n", presentation::terminal_text(&path.display().to_string())),
                    ),
                );
                frame.render_widget(
                    Paragraph::new(status_text).wrap(Wrap { trim: true }),
                    controls,
                );
            })?;
            if !event::poll(Duration::from_millis(100))? {
                continue;
            }
            let event = event::read()?;
            if let Screen::Settings(form) = &mut screen {
                if matches!(&event, Event::Key(key) if key.code == KeyCode::Esc)
                    || (form.input(event) && browser.apply_settings(form))
                {
                    screen = Screen::Main;
                }
                continue;
            }
            let Event::Key(key) = event else {
                continue;
            };
            if key.kind == KeyEventKind::Press
                && matches!(screen, Screen::Main)
                && matches!(key.code, KeyCode::PageUp | KeyCode::PageDown)
            {
                for _ in 0..5 {
                    browser.errors.scroll(key.code == KeyCode::PageDown);
                }
                continue;
            }
            if key.kind == KeyEventKind::Press
                && matches!(screen, Screen::Main)
                && browser.downloading()
                && matches!(key.code, KeyCode::Char('c' | 'C'))
            {
                browser.cancel_download();
                continue;
            }
            if key.kind != KeyEventKind::Press || browser.busy() {
                continue;
            }
            if browser.confirm.is_some() {
                if matches!(key.code, KeyCode::Char('y' | 'Y')) {
                    browser.accept_confirm();
                } else {
                    browser.cancel_confirm();
                }
                continue;
            }
            if matches!(screen, Screen::Errors) {
                match key.code {
                    KeyCode::Up => browser.errors.scroll(false),
                    KeyCode::Down => browser.errors.scroll(true),
                    KeyCode::Esc | KeyCode::Char('l' | 'L') => screen = Screen::Main,
                    _ => {}
                }
                continue;
            }
            if let Screen::Help(scroll) = &mut screen {
                if presentation::document_key(scroll, key.code, 'h') {
                    screen = Screen::Main;
                }
                continue;
            }
            if let Screen::About(scroll) = &mut screen {
                if presentation::document_key(scroll, key.code, 'v') {
                    screen = Screen::Main;
                }
                continue;
            }
            match key.code {
                KeyCode::Char('v' | 'V') => screen = Screen::About(0),
                KeyCode::Char('s' | 'S') => screen = browser.settings(),
                KeyCode::Char('l' | 'L') => screen = Screen::Errors,
                KeyCode::Char('h' | 'H') => screen = Screen::Help(0),
                KeyCode::Esc | KeyCode::Char('q') => return Ok(()),
                KeyCode::Char('r' | 'R') => {
                    if !browser.refresh() {
                        screen = browser.settings();
                    }
                }
                KeyCode::Tab | KeyCode::BackTab => browser.switch_tab(),
                KeyCode::Enter if browser.tab == Tab::Apps => browser.install_app(),
                KeyCode::Up if browser.tab == Tab::Apps => {
                    browser.app_selected = browser.app_selected.saturating_sub(1);
                }
                KeyCode::Down if browser.tab == Tab::Apps => {
                    browser.app_selected =
                        (browser.app_selected + 1).min(browser.apps().len().saturating_sub(1));
                }
                _ if browser.tab == Tab::Apps => {}
                KeyCode::Enter => browser.install(&mut screen),
                KeyCode::Char(' ') => browser.toggle_queued(&mut screen),
                KeyCode::Char('a' | 'A') => browser.queue_preset(&mut screen),
                KeyCode::Char('d' | 'D') => browser.download_queue(&mut screen),
                KeyCode::Char('e' | 'E') => browser.empty_queue(&mut screen),
                KeyCode::Char('k' | 'K') => browser.request_clear_kept(&mut screen),
                KeyCode::Char('u' | 'U') => browser.request_uninstall_selected(&mut screen),
                KeyCode::Char('x' | 'X') => browser.request_remove_unpublished(&mut screen),
                KeyCode::Up => browser.selected = browser.selected.saturating_sub(1),
                KeyCode::Down => {
                    browser.selected =
                        (browser.selected + 1).min(browser.visible.len().saturating_sub(1));
                }
                KeyCode::Left if browser.preset > 0 => browser.select_preset(browser.preset - 1),
                KeyCode::Right
                    if browser
                        .catalog
                        .as_ref()
                        .is_some_and(|catalog| browser.preset + 1 < catalog.presets.len()) =>
                {
                    browser.select_preset(browser.preset + 1);
                }
                _ => {}
            }
        }
    })
}
