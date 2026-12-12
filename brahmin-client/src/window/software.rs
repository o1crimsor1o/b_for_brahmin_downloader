//! The Windows window, drawn without a GPU.
//!
//! Winit supplies the window and its events, [`raster`] turns egui's output into pixels, and
//! softbuffer puts them on screen. Frames are drawn only when input arrives or egui asks for one.

mod raster;

use std::{num::NonZeroU32, rc::Rc, time::Instant};

use anyhow::{Context, Result};
use softbuffer::{Context as Display, Surface};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowId},
};

use super::App;

/// Opens a window and returns when it is closed. `create` runs once, before the first frame.
///
/// # Errors
///
/// Fails when the window cannot be opened, `create` fails, or a frame cannot be drawn.
pub fn run<A: App>(
    title: &str,
    viewport: egui::ViewportBuilder,
    create: impl FnOnce(&egui::Context) -> Result<A>,
) -> Result<()> {
    let event_loop = EventLoop::<Instant>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let context = egui::Context::default();
    context.set_request_repaint_callback(move |request| {
        if let Some(when) = Instant::now().checked_add(request.delay) {
            let _ = proxy.send_event(when);
        }
    });
    let mut host = Host {
        viewport: viewport.with_title(title),
        context,
        create: Some(create),
        window: None,
        next_frame: None,
        error: None,
    };
    event_loop.run_app(&mut host)?;
    host.error.map_or(Ok(()), Err)
}

/// Event loop state.
struct Host<A, Create> {
    /// Window settings.
    viewport: egui::ViewportBuilder,
    /// The egui context.
    context: egui::Context,
    /// Builds the app. Taken when the window opens.
    create: Option<Create>,
    /// The open window.
    window: Option<Desktop<A>>,
    /// Time of the next requested frame.
    next_frame: Option<Instant>,
    /// Error that ended the event loop, for [`run`] to return.
    error: Option<anyhow::Error>,
}

impl<A: App, Create: FnOnce(&egui::Context) -> Result<A>> ApplicationHandler<Instant>
    for Host<A, Create>
{
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let Some(create) = self.create.take() else {
            return;
        };
        match Desktop::open(event_loop, &self.context, &self.viewport, create) {
            Ok(window) => {
                window.window.request_redraw();
                self.window = Some(window);
            }
            Err(error) => {
                self.error = Some(error);
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, when: Instant) {
        self.next_frame = Some(self.next_frame.map_or(when, |pending| pending.min(when)));
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.next_frame.is_some_and(|when| when <= Instant::now()) {
            self.next_frame = None;
            if let Some(window) = &self.window {
                window.window.request_redraw();
            }
        }
        event_loop.set_control_flow(
            self.next_frame
                .map_or(ControlFlow::Wait, ControlFlow::WaitUntil),
        );
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(desktop) = self
            .window
            .as_mut()
            .filter(|window| window.window.id() == id)
        else {
            return;
        };
        if desktop
            .input
            .on_window_event(&desktop.window, &event)
            .repaint
        {
            desktop.window.request_redraw();
        }
        match event {
            WindowEvent::CloseRequested => {
                desktop.viewport.events.push(egui::ViewportEvent::Close);
                desktop.window.request_redraw();
            }
            WindowEvent::RedrawRequested => match desktop.paint(event_loop, &self.context) {
                Ok(false) => {}
                Ok(true) => event_loop.exit(),
                Err(error) => {
                    self.error = Some(error);
                    event_loop.exit();
                }
            },
            WindowEvent::Destroyed => event_loop.exit(),
            _ => {}
        }
    }
}

/// An open window and everything needed to draw it.
struct Desktop<A> {
    /// The winit window.
    window: Rc<Window>,
    /// Pixel surface of the window.
    surface: Surface<Rc<Window>, Rc<Window>>,
    /// Converts winit events to egui input.
    input: egui_winit::State,
    /// Window state that egui reads, including close requests.
    viewport: egui::ViewportInfo,
    /// Software renderer.
    raster: raster::Raster,
    /// Texture changes not given to the renderer yet. Frames made while minimized are not drawn, but
    /// egui sends each change only once.
    textures: egui::TexturesDelta,
    /// The window's contents.
    app: A,
}

impl<A: App> Desktop<A> {
    /// Creates the window, its surface, and the app.
    ///
    /// # Errors
    ///
    /// Fails when one of them cannot be created.
    fn open(
        event_loop: &ActiveEventLoop,
        context: &egui::Context,
        viewport: &egui::ViewportBuilder,
        create: impl FnOnce(&egui::Context) -> Result<A>,
    ) -> Result<Self> {
        let window = Rc::new(egui_winit::create_window(context, event_loop, viewport)?);
        let display = Display::new(Rc::clone(&window)).map_err(|err| anyhow::anyhow!("{err}"))?;
        let surface =
            Surface::new(&display, Rc::clone(&window)).map_err(|err| anyhow::anyhow!("{err}"))?;
        let input = egui_winit::State::new(
            context.clone(),
            egui::ViewportId::ROOT,
            event_loop,
            Some(window.scale_factor() as f32),
            window.theme(),
            None,
        );
        Ok(Self {
            window,
            surface,
            input,
            viewport: egui::ViewportInfo::default(),
            raster: raster::Raster::new(),
            textures: egui::TexturesDelta::default(),
            app: create(context)?,
        })
    }

    /// Draws a frame. Returns whether the window should close.
    ///
    /// # Errors
    ///
    /// Fails when the frame cannot be shown.
    fn paint(&mut self, event_loop: &ActiveEventLoop, context: &egui::Context) -> Result<bool> {
        let size = self.window.inner_size();
        // A minimized window has no drawable area. It can still be closed, and then the app has to
        // run so that it can refuse.
        let drawable = NonZeroU32::new(size.width).zip(NonZeroU32::new(size.height));
        if drawable.is_none() && !self.viewport.close_requested() {
            return Ok(false);
        }

        egui_winit::update_viewport_info(&mut self.viewport, context, &self.window, false);
        let mut input = self.input.take_egui_input(&self.window);
        input
            .viewports
            .insert(egui::ViewportId::ROOT, self.viewport.clone());
        let output = context.run_ui(input, |ui| self.app.ui(ui));
        let was_closed = self.viewport.close_requested();
        self.viewport.events.clear();

        self.input.handle_platform_output_with_event_loop(
            &self.window,
            event_loop,
            output.platform_output,
        );
        if let Some(viewport) = output.viewport_output.get(&egui::ViewportId::ROOT) {
            if viewport.commands.contains(&egui::ViewportCommand::Close)
                // The app can refuse to close while a download or install is running.
                || (was_closed
                    && !viewport
                        .commands
                        .contains(&egui::ViewportCommand::CancelClose))
            {
                return Ok(true);
            }
            egui_winit::process_viewport_commands(
                context,
                &mut self.viewport,
                viewport.commands.iter().cloned(),
                &self.window,
                &mut Vec::new(),
            );
        }

        self.textures.append(output.textures_delta);
        let Some((width, height)) = drawable else {
            return Ok(false);
        };
        self.surface
            .resize(width, height)
            .map_err(|err| anyhow::anyhow!("{err}"))?;
        let mut buffer = self
            .surface
            .buffer_mut()
            .map_err(|err| anyhow::anyhow!("{err}"))?;
        let meshes = context.tessellate(output.shapes, output.pixels_per_point);
        self.raster.draw(
            &mut buffer,
            size.width as usize,
            size.height as usize,
            meshes,
            std::mem::take(&mut self.textures),
            output.pixels_per_point,
        );
        self.window.pre_present_notify();
        buffer
            .present()
            .map_err(|err| anyhow::anyhow!("{err}"))
            .context("presenting the Windows installer window")?;
        Ok(false)
    }
}
