//! Opens the downloader and pack installer windows.
//!
//! Windows builds draw in software because some players have missing or broken OpenGL drivers, as
//! virtual machines do. Other systems use eframe. Both provide the same `run` function, so the
//! screens only implement [`App`].

#[cfg(windows)]
mod software;
#[cfg(windows)]
pub use software::run;

/// A window's contents.
pub trait App {
    /// Draws one frame.
    fn ui(&mut self, ui: &mut egui::Ui);
}

/// Opens a window and returns when it is closed. `create` runs once, before the first frame.
///
/// # Errors
///
/// Fails when the window cannot be opened or `create` fails.
#[cfg(not(windows))]
pub fn run<A: App + 'static>(
    title: &str,
    viewport: egui::ViewportBuilder,
    create: impl FnOnce(&egui::Context) -> anyhow::Result<A> + 'static,
) -> anyhow::Result<()> {
    /// Adapts an [`App`] to eframe.
    struct Native<A>(A);

    impl<A: App> eframe::App for Native<A> {
        fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
            brahmin_core::presentation::gui_clear_color()
        }

        fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
            self.0.ui(ui);
        }
    }

    eframe::run_native(
        title,
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |context| Ok(Box::new(Native(create(&context.egui_ctx)?)))),
    )
    .map_err(|error| anyhow::anyhow!("{error}"))
}
