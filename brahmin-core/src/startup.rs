//! Shared WebView assets for the downloader and publisher startup screens.

pub const COMPONENT_JS: &str = include_str!("../assets/startup.mjs");
pub const THEMES_CSS: &str = include_str!("../assets/themes.css");

pub const LOGO_SIZE: usize = 64;
pub const LOGO_RGBA: &[u8; LOGO_SIZE * LOGO_SIZE * 4] =
    include_bytes!("../assets/b-for-brahmin-logo.rgba");
pub const CLASSIC_BACKGROUND: (u8, u8, u8) = (12, 18, 24);
pub const CLASSIC_ACCENT: (u8, u8, u8) = (63, 220, 176);

/// Downsample the shared logo for a three-row terminal banner.
pub fn terminal_logo() -> [[Option<(u8, u8, u8)>; 8]; 3] {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            let index = ((row * 20 + 12) * LOGO_SIZE + column * 8 + 4) * 4;
            (LOGO_RGBA[index + 3] >= 128)
                .then(|| (LOGO_RGBA[index], LOGO_RGBA[index + 1], LOGO_RGBA[index + 2]))
        })
    })
}
