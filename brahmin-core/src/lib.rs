//! Shared contracts and logic for the B for Brahmin Publisher and Downloader.
//!
//! Both apps depend on this crate for their JSON formats, path and hash validation, and Proton
//! Drive access. It holds no app-specific workflow: publishing lives in `brahmin-admin` and
//! installing lives in `brahmin-client`.
//!
//! The `gui` feature adds [`presentation`], the shared egui look and Settings form.

pub mod backend;
pub mod catalog;
pub mod client_state;
pub mod detection;
pub mod integrity;
pub mod manifest;
pub mod pack;
pub mod palette;
pub mod parallel;
#[cfg(feature = "gui")]
pub mod presentation;
pub mod release;
pub mod share_settings;
pub mod size;
pub mod startup;
