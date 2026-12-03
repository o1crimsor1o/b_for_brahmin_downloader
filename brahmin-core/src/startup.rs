//! Shared WebView assets for the downloader and publisher startup screens.

pub const COMPONENT_JS: &str = include_str!("../assets/startup.mjs");
pub const THEMES_CSS: &str = include_str!("../assets/themes.css");

#[cfg(feature = "gui")]
pub const GUI_LOGO_SIZE: usize = 256;
#[cfg(feature = "gui")]
pub const GUI_LOGO_RGBA: &[u8; GUI_LOGO_SIZE * GUI_LOGO_SIZE * 4] =
    include_bytes!("../assets/brahmin-gui-badge.rgba");
