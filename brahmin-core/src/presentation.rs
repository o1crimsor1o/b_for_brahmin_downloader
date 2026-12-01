//! Shared native status bars and About content for the publisher and downloader.

use std::time::Instant;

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

    fn steps(&self) -> [(usize, f32, bool); 2] {
        let seconds = self.started.elapsed().as_secs_f64();
        [0.0, 0.45].map(|offset| {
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

        let mut counters = PROCESS_MEMORY_COUNTERS::default();
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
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
pub fn gui_status(ui: &mut egui::Ui, herd: &mut Herd, status: &str) {
    use egui::{Color32, Pos2, Rect, Vec2};
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(100));
    egui::Panel::bottom("brahmin_status")
        .resizable(false)
        .show(ui, |ui| {
            let steps = herd.steps();
            let texture = herd.texture.get_or_insert_with(|| {
                ui.ctx().load_texture(
                    "brahmin-walk",
                    egui::ColorImage::from_rgba_unmultiplied([WIDTH, HEIGHT * FRAMES], WALK),
                    egui::TextureOptions::NEAREST,
                )
            });
            let (track, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), egui::Sense::hover());
            let travel = (track.width() - 32.0).max(0.0);
            let painter = ui.painter().with_clip_rect(track);
            for (frame, position, left) in steps {
                let origin = track.min + Vec2::new(position * travel, 0.0);
                let image = Rect::from_min_size(origin, Vec2::new(32.0, 16.0));
                let (start, end) = if left { (1.0, 0.0) } else { (0.0, 1.0) };
                let uv = Rect {
                    min: Pos2::new(start, frame as f32 / FRAMES as f32),
                    max: Pos2::new(end, (frame + 1) as f32 / FRAMES as f32),
                };
                painter.image(texture.id(), image, uv, Color32::WHITE);
            }
            ui.label(egui::RichText::new(status));
        });
}

#[cfg(feature = "gui")]
pub fn gui_about(ui: &mut egui::Ui, details: &[(&str, String)]) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.heading("About");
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
        ui.hyperlink_to("B-for-Brahmin mod manager", FAMILY);
        ui.label("MIT License · o1crimsor1o");
    });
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
        "MIT License · o1crimsor1o".into(),
    ]);
    settings::tui_document("About", lines.join("\n"), area, scroll)
}

#[cfg(feature = "tui")]
pub fn tui_status(herd: &Herd, status: &str, width: u16) -> ratatui::widgets::Paragraph<'static> {
    use ratatui::{
        style::{Color, Stylize},
        text::{Line, Span},
        widgets::{Paragraph, Wrap},
    };
    let width = usize::from(width);
    let mut track = vec![Span::raw(" "); width];
    let travel = width.saturating_sub(8);
    for (frame, position, left) in herd.steps() {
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
    let (r, g, b) = crate::startup::CLASSIC_BACKGROUND;
    Paragraph::new(vec![Line::from(track), Line::from(terminal_text(status))])
        .bg(Color::Rgb(r, g, b))
        .wrap(Wrap { trim: false })
}

mod settings;
pub use settings::*;
