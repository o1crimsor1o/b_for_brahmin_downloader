//! Shared native status bars and About content for the publisher and downloader.
//!
//! Everything here needs the `gui` feature. Both apps call these helpers so that their windows stay
//! consistent. The look itself is described in `docs/core.md`.

use std::time::Instant;

use crate::palette;

/// Width of one sprite frame in pixels.
const WIDTH: usize = 64;
/// Height of one sprite frame in pixels.
const HEIGHT: usize = 32;
/// Frames in the walk cycle.
const FRAMES: usize = 8;
/// Size of one RGBA frame.
const FRAME_BYTES: usize = WIDTH * HEIGHT * 4;
// Walking sprite reused from the MIT-licensed B-for-Brahmin mod manager.
/// Eight frames stacked vertically, as unmultiplied RGBA facing right.
const WALK: &[u8; FRAMES * FRAME_BYTES] = include_bytes!("../assets/brahmin-walk.rgba");
/// Source repository linked from About.
const REPOSITORY: &str = "https://github.com/o1crimsor1o/b_for_brahmin_downloader";
/// Mod manager repository linked from About.
const FAMILY: &str = "https://github.com/o1crimsor1o/b_for_brahmin";

/// Animation state for the walking Brahmins.
pub struct Herd {
    /// Start of the animation, so motion follows time rather than frame rate.
    started: Instant,
    /// Sprite sheet, uploaded the first time it is drawn.
    #[cfg(feature = "gui")]
    texture: Option<egui::TextureHandle>,
}

impl Herd {
    /// Starts the animation now.
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            #[cfg(feature = "gui")]
            texture: None,
        }
    }

    /// Returns each walker's sprite frame, track position from 0 to 1, and whether it faces left.
    /// `offsets` spaces the walkers along a two-unit round trip.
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

/// Describes this build in one line. `interface` names how it runs, such as `Desktop`.
pub fn build(interface: &str) -> String {
    format!(
        "Version {} · {interface} · {} / {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

/// Returns the labeled build details captured by `build.rs`.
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

/// Returns this process's resident memory for display, or `None` when the platform does not report
/// it.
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

/// Converts a palette color for egui.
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

/// Draws the bottom status bar: two walking Brahmins above the status text.
#[cfg(feature = "gui")]
pub fn gui_status(ui: &mut egui::Ui, herd: &mut Herd, status: &str) {
    egui::Panel::bottom("brahmin_status")
        .resizable(false)
        .show(ui, |ui| {
            gui_walk(ui, herd, 16.0, [0.0, 0.45]);
            ui.label(status);
        });
}

/// Draws the downloader's larger herd of three walking Brahmins.
#[cfg(feature = "gui")]
pub fn gui_downloader_herd(ui: &mut egui::Ui, herd: &mut Herd) {
    gui_walk(ui, herd, 32.0, [0.0, 0.68, 1.36]);
}

/// Draws walking Brahmins across the available width and keeps the animation repainting.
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

/// Draws the About view. `details` adds the app's own rows below the build details.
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

mod settings;
pub use settings::*;
