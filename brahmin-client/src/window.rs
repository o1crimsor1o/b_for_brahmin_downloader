#[cfg(windows)]
mod software;
#[cfg(windows)]
pub use software::run;

pub trait App {
    fn ui(&mut self, ui: &mut egui::Ui);
}

#[cfg(not(windows))]
pub fn run<A: App + 'static>(
    title: &str,
    viewport: egui::ViewportBuilder,
    create: impl FnOnce(&egui::Context) -> anyhow::Result<A> + 'static,
) -> anyhow::Result<()> {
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
