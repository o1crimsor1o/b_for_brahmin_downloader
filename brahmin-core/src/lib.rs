pub mod backend;
pub mod catalog;
pub mod client_state;
pub mod detection;
pub mod integrity;
pub mod manifest;
pub mod palette;
#[cfg(any(feature = "gui", feature = "tui"))]
pub mod presentation;
pub mod share_settings;
pub mod size;
pub mod startup;
