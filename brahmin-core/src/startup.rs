//! Shared WebView assets for the downloader and publisher startup screens.

/// The `<brahmin-startup>` web component. See `docs/core.md` for its mounting contract.
pub const COMPONENT_JS: &str = include_str!("../assets/startup.mjs");
/// B for Brahmin theme colors as CSS custom properties. The `brahmin` theme matches
/// [`crate::palette`].
pub const THEMES_CSS: &str = include_str!("../assets/themes.css");

/// Width and height of [`GUI_LOGO_RGBA`] in pixels.
#[cfg(feature = "gui")]
pub const GUI_LOGO_SIZE: usize = 256;
/// The family badge as unmultiplied RGBA, for window icons and title bands.
#[cfg(feature = "gui")]
pub const GUI_LOGO_RGBA: &[u8; GUI_LOGO_SIZE * GUI_LOGO_SIZE * 4] =
    include_bytes!("../assets/brahmin-gui-badge.rgba");
