//! Shared native status bars and About content for the publisher and downloader.

use std::time::Instant;

use crate::palette;

const WIDTH: usize = 64;
const HEIGHT: usize = 32;
const FRAMES: usize = 8;
const FRAME_BYTES: usize = WIDTH * HEIGHT * 4;
// Walking sprite reused from the MIT-licensed B-for-Brahmin mod manager.
const WALK: &[u8; FRAMES * FRAME_BYTES] = include_bytes!("../assets/brahmin-walk.rgba");
const REPOSITORY: &str = "https://github.com/o1crimsor1o/b_for_brahmin_downloader";
const FAMILY: &str = "https://github.com/o1crimsor1o/b_for_brahmin";

pub struct Herd {
    started: Instant,
    #[cfg(feature = "gui")]
    texture: Option<egui::TextureHandle>,
}

impl Herd {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            #[cfg(feature = "gui")]
            texture: None,
        }
    }

    fn steps<const N: usize>(&self, offsets: [f64; N]) -> [(usize, f32, bool); N] {
        let seconds = self.started.elapsed().as_secs_f64();
        offsets.map(|offset| {
            let stride = (seconds / 0.14 + offset * FRAMES as f64) as usize % FRAMES;
            let position = (seconds * 0.16 + offset).rem_euclid(2.0);
            let left = position >= 1.0;
            (stride, (1.0 - (position - 1.0).abs()) as f32, left)
        })
    }
}

impl Default for Herd {
    fn default() -> Self {
        Self::new()
    }
}

pub fn build(interface: &str) -> String {
    format!(
        "Version {} · {interface} · {} / {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

fn build_details() -> [(&'static str, &'static str); 5] {
    [
        ("Build target", env!("BRAHMIN_BUILD_TARGET")),
        ("Build profile", env!("BRAHMIN_BUILD_PROFILE")),
        (
            "Rust compiler",
            option_env!("BRAHMIN_BUILD_COMPILER").unwrap_or("Unavailable"),
        ),
        (
            "Git revision",
            option_env!("BRAHMIN_BUILD_REVISION").unwrap_or("Unavailable"),
        ),
        (
            "Revision date",
            option_env!("BRAHMIN_BUILD_REVISION_DATE").unwrap_or("Unavailable"),
        ),
    ]
}

pub fn memory() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let kib: u64 = status.lines().find_map(|line| {
            line.strip_prefix("VmRSS:")?
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        })?;
        Some(format!("{:.1} MiB resident memory", kib as f64 / 1024.0))
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::{
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::GetCurrentProcess,
        };

        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        // The current-process pseudo-handle needs no cleanup. The buffer has the stated size.
        let success =
            unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
        (success != 0).then(|| {
            format!(
                "{:.1} MiB resident memory",
                counters.WorkingSetSize as f64 / 1048576.0
            )
        })
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        None
    }
}

#[cfg(feature = "gui")]
pub fn color32((r, g, b): palette::Rgb) -> egui::Color32 {
    egui::Color32::from_rgb(r, g, b)
}

/// Applies the Brahmin family look: palette, outlined fields and buttons, the accent selection bar, and text
/// sizes large enough to read comfortably.
#[cfg(feature = "gui")]
pub fn gui_style(ctx: &egui::Context) {
    use egui::{FontId, Stroke, TextStyle};
    use palette::*;
    let stroke = |color| Stroke::new(1.0, color32(color));
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = color32(BACKGROUND);
    visuals.window_fill = color32(SURFACE);
    visuals.window_stroke = stroke(BOX);
    visuals.faint_bg_color = color32(SURFACE);
    visuals.extreme_bg_color = color32(FIELD);
    visuals.text_edit_bg_color = Some(color32(FIELD));
    visuals.code_bg_color = color32(RAISED);
    visuals.hyperlink_color = color32(ACCENT);
    visuals.weak_text_color = Some(color32(TEXT_DIM));
    visuals.warn_fg_color = color32(WARNING);
    visuals.error_fg_color = color32(DANGER);
    visuals.selection.bg_fill = color32(ACCENT);
    visuals.selection.stroke = stroke(INK);
    let widgets = &mut visuals.widgets;
    for (state, fill, outline) in [
        (&mut widgets.noninteractive, SURFACE, LINE),
        (&mut widgets.inactive, RAISED, BOX),
        (&mut widgets.hovered, HEADER, ACCENT),
        (&mut widgets.active, HEADER, ACCENT_HI),
        (&mut widgets.open, RAISED, ACCENT),
    ] {
        state.bg_fill = color32(fill);
        state.weak_bg_fill = color32(fill);
        state.bg_stroke = stroke(outline);
        state.fg_stroke = stroke(TEXT);
    }
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        for (text, size) in [
            (TextStyle::Heading, 22.0),
            (TextStyle::Body, 17.0),
            (TextStyle::Button, 17.0),
            (TextStyle::Small, 14.0),
        ] {
            style.text_styles.insert(text, FontId::proportional(size));
        }
        style
            .text_styles
            .insert(TextStyle::Monospace, FontId::monospace(15.0));
        style.spacing.interact_size.y = 28.0;
    });
}

/// The window background behind the root view, for `eframe::App::clear_color`.
#[cfg(feature = "gui")]
pub fn gui_clear_color() -> [f32; 4] {
    color32(palette::BACKGROUND).to_normalized_gamma_f32()
}

/// The app's title band: logo, uppercase name, and the app's role in the accent color.
#[cfg(feature = "gui")]
pub fn gui_brand(ui: &mut egui::Ui, logo: &egui::TextureHandle, role: &str) {
    use palette::{ACCENT, BAND, TEXT};
    let band = egui::Frame::NONE
        .fill(color32(BAND))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.image((logo.id(), egui::vec2(42.0, 42.0)));
                ui.label(
                    egui::RichText::new("B FOR BRAHMIN")
                        .size(28.0)
                        .strong()
                        .color(color32(TEXT)),
                );
                ui.label(
                    egui::RichText::new(role.to_uppercase())
                        .size(18.0)
                        .strong()
                        .color(color32(ACCENT)),
                );
            });
        })
        .response
        .rect;
    ui.painter().hline(
        band.x_range(),
        band.max.y,
        egui::Stroke::new(2.0, color32(ACCENT)),
    );
    ui.add_space(4.0);
}

/// A box title: a header strip with an accent edge and the title in capitals.
#[cfg(feature = "gui")]
pub fn gui_heading(ui: &mut egui::Ui, title: impl AsRef<str>) {
    use palette::{ACCENT, HEADER, TEXT};
    let strip = egui::Frame::NONE
        .fill(color32(HEADER))
        .inner_margin(egui::Margin {
            left: 11,
            right: 8,
            top: 4,
            bottom: 4,
        })
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                egui::RichText::new(title.as_ref().to_uppercase())
                    .heading()
                    .strong()
                    .color(color32(TEXT)),
            );
        })
        .response
        .rect;
    ui.painter().rect_filled(
        egui::Rect::from_min_max(strip.min, egui::pos2(strip.min.x + 3.0, strip.max.y)),
        0.0,
        color32(ACCENT),
    );
}

#[cfg(feature = "gui")]
pub fn gui_status(ui: &mut egui::Ui, herd: &mut Herd, status: &str) {
    egui::Panel::bottom("brahmin_status")
        .resizable(false)
        .show(ui, |ui| {
            gui_walk(ui, herd, 16.0, [0.0, 0.45]);
            ui.label(status);
        });
}

#[cfg(feature = "gui")]
pub fn gui_downloader_herd(ui: &mut egui::Ui, herd: &mut Herd) {
    gui_walk(ui, herd, 32.0, [0.0, 0.68, 1.36]);
}

#[cfg(feature = "gui")]
fn gui_walk<const N: usize>(ui: &mut egui::Ui, herd: &mut Herd, height: f32, offsets: [f64; N]) {
    use egui::{Color32, Pos2, Rect, Vec2};
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(100));
    let steps = herd.steps(offsets);
    let texture = herd.texture.get_or_insert_with(|| {
        ui.ctx().load_texture(
            "brahmin-walk",
            egui::ColorImage::from_rgba_unmultiplied([WIDTH, HEIGHT * FRAMES], WALK),
            egui::TextureOptions::NEAREST,
        )
    });
    let (track, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), height + 2.0),
        egui::Sense::hover(),
    );
    let size = Vec2::new(height * WIDTH as f32 / HEIGHT as f32, height);
    let travel = (track.width() - size.x).max(0.0);
    let painter = ui.painter().with_clip_rect(track);
    for (frame, position, left) in steps {
        let origin = track.min + Vec2::new(position * travel, 0.0);
        let image = Rect::from_min_size(origin, size);
        let (start, end) = if left { (1.0, 0.0) } else { (0.0, 1.0) };
        let uv = Rect {
            min: Pos2::new(start, frame as f32 / FRAMES as f32),
            max: Pos2::new(end, (frame + 1) as f32 / FRAMES as f32),
        };
        painter.image(texture.id(), image, uv, Color32::WHITE);
    }
}

#[cfg(feature = "gui")]
pub fn gui_about(ui: &mut egui::Ui, details: &[(&str, String)]) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        gui_heading(ui, "About");
        ui.label(build("Desktop"));
        if let Some(memory) = memory() {
            ui.label(memory);
        }
        egui::Grid::new("about_details").show(ui, |ui| {
            let rows = build_details().into_iter().chain(
                details
                    .iter()
                    .map(|(label, value)| (*label, value.as_str())),
            );
            for (label, value) in rows {
                ui.label(label);
                ui.add(egui::Label::new(value).selectable(true));
                ui.end_row();
            }
        });
        ui.separator();
        ui.hyperlink_to("Project repository", REPOSITORY);
        ui.hyperlink_to("B for Brahmin mod manager", FAMILY);
        ui.label("MIT License · o1CRiMSON1o");
    });
}

#[cfg(feature = "tui")]
pub fn tui_color((r, g, b): palette::Rgb) -> ratatui::style::Color {
    ratatui::style::Color::Rgb(r, g, b)
}

/// A titled box with a visible outline and the title in the accent color.
#[cfg(feature = "tui")]
pub fn tui_box<'a>() -> ratatui::widgets::Block<'a> {
    use ratatui::style::{Modifier, Style};
    ratatui::widgets::Block::bordered()
        .border_style(Style::new().fg(tui_color(palette::BOX)))
        .title_style(
            Style::new()
                .fg(tui_color(palette::ACCENT))
                .add_modifier(Modifier::BOLD),
        )
}

/// Paints the Brahmin background and text color behind the whole frame.
#[cfg(feature = "tui")]
pub fn tui_background(frame: &mut ratatui::Frame<'_>) {
    let style = ratatui::style::Style::new()
        .fg(tui_color(palette::TEXT))
        .bg(tui_color(palette::BACKGROUND));
    frame.render_widget(ratatui::widgets::Block::new().style(style), frame.area());
}

/// The selection bar: ink text on the accent color.
#[cfg(feature = "tui")]
pub fn tui_selected() -> ratatui::style::Style {
    ratatui::style::Style::new()
        .fg(tui_color(palette::INK))
        .bg(tui_color(palette::ACCENT))
        .add_modifier(ratatui::style::Modifier::BOLD)
}

/// Keep external values on a single terminal line and strip terminal controls.
#[cfg(feature = "tui")]
pub fn terminal_text(value: &str) -> String {
    value
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

#[cfg(feature = "tui")]
pub fn tui_about(
    details: &[(&str, String)],
    area: ratatui::layout::Rect,
    scroll: &mut u16,
) -> ratatui::widgets::Paragraph<'static> {
    let mut lines = vec![build("Terminal"), String::new()];
    if let Some(memory) = memory() {
        lines.push(memory);
    }
    lines.extend(
        build_details()
            .into_iter()
            .map(|(label, value)| format!("{label}  {value}")),
    );
    lines.push(String::new());
    lines.extend(
        details
            .iter()
            .map(|(label, value)| format!("{label}  {}", terminal_text(value))),
    );
    lines.extend([
        String::new(),
        REPOSITORY.into(),
        FAMILY.into(),
        "MIT License · o1CRiMSON1o".into(),
    ]);
    settings::tui_document("About", lines.join("\n"), area, scroll)
}

#[cfg(feature = "tui")]
pub fn tui_status(
    herd: &Herd,
    status: &str,
    width: u16,
    height: u16,
) -> ratatui::widgets::Paragraph<'static> {
    use ratatui::{
        style::Stylize,
        text::Line,
        widgets::{Paragraph, Wrap},
    };

    let width = usize::from(width);
    let mut lines = if height >= 7 && width >= TERMINAL_RIDER_WIDTH {
        let [(.., position, left)] = herd.steps([0.0]);
        let offset = (position * (width - TERMINAL_RIDER_WIDTH) as f32) as usize;
        terminal_rider(offset, left)
    } else {
        Vec::new()
    };
    if lines.len() + 1 < usize::from(height) {
        lines.push(terminal_walk(herd, width));
    }
    lines.push(Line::from(terminal_text(status)));
    Paragraph::new(lines)
        .bg(tui_color(palette::BACKGROUND))
        .wrap(Wrap { trim: false })
}

#[cfg(feature = "tui")]
fn terminal_walk(herd: &Herd, width: usize) -> ratatui::text::Line<'static> {
    use ratatui::{
        style::{Color, Stylize},
        text::{Line, Span},
    };

    let mut track = vec![Span::raw(" "); width];
    let travel = width.saturating_sub(8);
    for (frame, position, left) in herd.steps([0.0, 0.68, 1.36]) {
        let offset = (position * travel as f32) as usize;
        for column in 0..8 {
            let x = if left { 7 - column } else { column } * 8 + 4;
            let pixel = |y: usize| {
                let i = frame * FRAME_BYTES + (y * WIDTH + x) * 4;
                (WALK[i + 3] >= 128).then(|| Color::Rgb(WALK[i], WALK[i + 1], WALK[i + 2]))
            };
            let span = match (pixel(10), pixel(23)) {
                (Some(top), Some(bottom)) => Span::raw("▀").fg(top).bg(bottom),
                (Some(top), None) => Span::raw("▀").fg(top),
                (None, Some(bottom)) => Span::raw("▄").fg(bottom),
                (None, None) => continue,
            };
            if let Some(cell) = track.get_mut(offset + column) {
                *cell = span;
            }
        }
    }
    Line::from(track)
}

mod settings;
pub use settings::*;

/// Render a compact, hand-drawn half-block badge with a text-only narrow layout.
#[cfg(feature = "tui")]
pub fn tui_brand(title: &str, width: u16) -> Vec<ratatui::text::Line<'static>> {
    use ratatui::{
        style::{Color, Style},
        text::{Line, Span},
    };

    const ART: &str = include_str!("../assets/brahmin-terminal-badge.txt");
    const WIDTH: usize = 12;
    if usize::from(width) < WIDTH + 2 + title.chars().count() {
        return vec![Line::raw(title.to_owned())];
    }
    let color = |pixel: u8| match pixel {
        b'H' => Some(Color::LightMagenta),
        b'E' => Some(Color::DarkGray),
        b'M' => Some(Color::White),
        b'R' => Some(Color::Magenta),
        b'T' => Some(Color::Cyan),
        _ => None,
    };
    let rows: Vec<_> = ART.lines().map(str::as_bytes).collect();
    rows.as_chunks::<2>()
        .0
        .iter()
        .enumerate()
        .map(|(row, pair)| {
            let mut spans: Vec<_> = pair[0]
                .iter()
                .zip(pair[1])
                .map(|(&upper, &lower)| match (color(upper), color(lower)) {
                    (Some(top), Some(bottom)) => Span::styled("▀", Style::new().fg(top).bg(bottom)),
                    (Some(top), None) => Span::styled("▀", Style::new().fg(top)),
                    (None, Some(bottom)) => Span::styled("▄", Style::new().fg(bottom)),
                    (None, None) => Span::raw(" "),
                })
                .collect();
            if row == 1 {
                spans.push(Span::raw(format!("  {title}")));
            }
            Line::from(spans)
        })
        .collect()
}

#[cfg(feature = "tui")]
const TERMINAL_RIDER_WIDTH: usize = 35;

/// Reserve more room for the rider when the terminal can still show the lists.
#[cfg(feature = "tui")]
pub fn tui_status_height(width: u16, height: u16) -> u16 {
    if usize::from(width) >= TERMINAL_RIDER_WIDTH && height >= 38 {
        7
    } else {
        3
    }
}

#[cfg(feature = "tui")]
fn terminal_rider(offset: usize, left: bool) -> Vec<ratatui::text::Line<'static>> {
    use ratatui::{
        style::{Color, Stylize},
        text::{Line, Span},
    };

    const ART: &str = include_str!("../assets/brahmin-terminal-rider.txt");
    let color = |pixel| match pixel {
        b'c' => Some(Color::Rgb(248, 223, 174)),
        b'p' => Some(Color::Rgb(255, 159, 203)),
        b'P' => Some(Color::Rgb(188, 100, 149)),
        b'm' => Some(Color::Rgb(223, 84, 140)),
        b'M' => Some(Color::Rgb(161, 54, 105)),
        b'e' => Some(Color::Rgb(41, 19, 35)),
        b'w' => Some(Color::Rgb(255, 217, 228)),
        b'k' => Some(Color::Rgb(112, 82, 100)),
        _ => None,
    };
    let rows: Vec<_> = ART.lines().map(str::as_bytes).collect();
    rows.as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let mut spans = vec![Span::raw(" ".repeat(offset))];
            spans.extend((0..TERMINAL_RIDER_WIDTH).map(|column| {
                let x = if left {
                    TERMINAL_RIDER_WIDTH - 1 - column
                } else {
                    column
                };
                let pixel = |row: usize| color(pair[row].get(x).copied().unwrap_or(b' '));
                match (pixel(0), pixel(1)) {
                    (Some(top), Some(bottom)) => Span::raw("▀").fg(top).bg(bottom),
                    (Some(top), None) => Span::raw("▀").fg(top),
                    (None, Some(bottom)) => Span::raw("▄").fg(bottom),
                    (None, None) => Span::raw(" "),
                }
            }));
            Line::from(spans)
        })
        .collect()
}
