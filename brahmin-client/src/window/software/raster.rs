//! Converts egui's output for the software renderer.
//!
//! The renderer is built against egui 0.34, exposed here as `egui_raster`, while the workspace uses
//! a newer egui. The types are nearly the same but distinct, so each one is copied across.

use egui::{TextureFilter, TextureOptions, TextureWrapMode, epaint::Primitive};
use egui_raster as raster;
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};

/// The software renderer with its textures.
pub struct Raster(EguiSoftwareRender);

impl Raster {
    /// Creates a renderer. Caching is off.
    pub fn new() -> Self {
        Self(EguiSoftwareRender::new(ColorFieldOrder::Bgra).with_caching(false))
    }

    /// Draws one frame over a plain background. `scale` is the number of pixels per point.
    pub fn draw(
        &mut self,
        buffer: &mut [u32],
        width: usize,
        height: usize,
        meshes: Vec<egui::ClippedPrimitive>,
        textures: egui::TexturesDelta,
        scale: f32,
    ) {
        let (r, g, b) = brahmin_core::palette::BACKGROUND;
        buffer.fill(u32::from_be_bytes([0, r, g, b]));
        let mut pixels = BufferMutRef::new(bytemuck::cast_slice_mut(buffer), width, height);
        let meshes: Vec<_> = meshes.into_iter().filter_map(mesh).collect();
        self.0
            .render(&mut pixels, &meshes, &texture_updates(&textures), scale);
    }
}

// The rasterizer consumes egui 0.34 meshes. Convert at the drawing boundary
// so the app, input handling, and text layout all use the workspace's egui.
/// Converts a mesh. Returns `None` for a GPU paint callback, which the renderer cannot draw.
fn mesh(clipped: egui::ClippedPrimitive) -> Option<raster::ClippedPrimitive> {
    let Primitive::Mesh(mesh) = clipped.primitive else {
        return None;
    };
    let vertices = mesh
        .vertices
        .into_iter()
        .map(|vertex| raster::epaint::Vertex {
            pos: point(vertex.pos),
            uv: point(vertex.uv),
            color: color(vertex.color),
        })
        .collect();
    Some(raster::ClippedPrimitive {
        clip_rect: raster::Rect::from_min_max(
            point(clipped.clip_rect.min),
            point(clipped.clip_rect.max),
        ),
        primitive: raster::epaint::Primitive::Mesh(raster::Mesh {
            indices: mesh.indices,
            vertices,
            texture_id: texture_id(mesh.texture_id),
        }),
    })
}

/// Converts texture changes.
fn texture_updates(textures: &egui::TexturesDelta) -> raster::TexturesDelta {
    raster::TexturesDelta {
        set: textures
            .set
            .iter()
            .flat_map(|(&id, updates)| {
                updates.iter().map(move |update| {
                    let egui::ImageData::Color(image) = &update.image;
                    let image = raster::ColorImage::new(
                        image.size,
                        image.pixels.iter().copied().map(color).collect(),
                    );
                    (
                        texture_id(id),
                        raster::epaint::ImageDelta {
                            image: image.into(),
                            options: texture_options(update.options),
                            pos: update.pos,
                        },
                    )
                })
            })
            .collect(),
        free: textures.free.iter().copied().map(texture_id).collect(),
    }
}

/// Converts texture sampling settings.
fn texture_options(options: TextureOptions) -> raster::TextureOptions {
    raster::TextureOptions {
        magnification: filter(options.magnification),
        minification: filter(options.minification),
        wrap_mode: match options.wrap_mode {
            TextureWrapMode::ClampToEdge => raster::TextureWrapMode::ClampToEdge,
            TextureWrapMode::Repeat => raster::TextureWrapMode::Repeat,
            TextureWrapMode::MirroredRepeat => raster::TextureWrapMode::MirroredRepeat,
        },
        mipmap_mode: options.mipmap_mode.map(filter),
    }
}

/// Converts a texture filter.
fn filter(value: TextureFilter) -> raster::TextureFilter {
    match value {
        TextureFilter::Nearest => raster::TextureFilter::Nearest,
        TextureFilter::Linear => raster::TextureFilter::Linear,
    }
}

/// Converts a texture ID.
fn texture_id(id: egui::TextureId) -> raster::TextureId {
    match id {
        egui::TextureId::Managed(id) => raster::TextureId::Managed(id),
        egui::TextureId::User(id) => raster::TextureId::User(id),
    }
}

/// Converts a position.
fn point(value: egui::Pos2) -> raster::Pos2 {
    raster::pos2(value.x, value.y)
}

/// Converts a color.
fn color(value: egui::Color32) -> raster::Color32 {
    let [r, g, b, a] = value.to_array();
    raster::Color32::from_rgba_premultiplied(r, g, b, a)
}
