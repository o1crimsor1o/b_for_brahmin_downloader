use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
};

use anyhow::{Context, Result};
use brahmin_core::{backend::PublicLinkBackend, manifest::Manifest};

use crate::download::{self, InstallResult};

#[cfg(feature = "gui")]
mod gui;
#[cfg(feature = "gui")]
pub use gui::run as gui;
#[cfg(feature = "tui")]
mod tui;
#[cfg(feature = "tui")]
pub use tui::run as tui;

#[derive(Clone)]
pub struct Connection {
    pub link: String,
    pub password: Option<String>,
}

pub struct Browser {
    connection: Option<Connection>,
    catalog: Option<Arc<Manifest>>,
    selected: usize,
    status: String,
    pending: Option<mpsc::Receiver<Result<Outcome>>>,
}

enum Outcome {
    Catalog(Connection, Arc<Manifest>),
    Installed(InstallResult),
}

impl Browser {
    fn new() -> Self {
        Self {
            connection: None,
            catalog: None,
            selected: 0,
            status: String::new(),
            pending: None,
        }
    }

    fn busy(&self) -> bool {
        self.pending.is_some()
    }

    fn load(&mut self, connection: Connection) {
        if self.busy() {
            return;
        }
        self.connection = None;
        self.catalog = None;
        self.selected = 0;
        self.start("Loading catalog…", move || {
            let backend = PublicLinkBackend::new(connection.password.clone());
            let catalog =
                runtime()?.block_on(download::load_manifest(&backend, &connection.link))?;
            Ok(Outcome::Catalog(connection, Arc::new(catalog)))
        });
    }

    fn install(&mut self, root: PathBuf) {
        if self.busy() {
            return;
        }
        let Some((connection, catalog)) = self.connection.clone().zip(self.catalog.clone()) else {
            return;
        };
        if self.selected >= catalog.mods.len() {
            return;
        }
        let selected = self.selected;
        self.start("Downloading and verifying bundle…", move || {
            let backend = PublicLinkBackend::new(connection.password);
            let result = runtime()?.block_on(download::install(
                &backend,
                &connection.link,
                &catalog.mods[selected],
                &root,
            ))?;
            Ok(Outcome::Installed(result))
        });
    }

    fn start(&mut self, status: &str, work: impl FnOnce() -> Result<Outcome> + Send + 'static) {
        let (sender, receiver) = mpsc::channel();
        match thread::Builder::new()
            .name("brahmin-download".into())
            .spawn(move || {
                let _ = sender.send(work());
            }) {
            Ok(_) => {
                self.status = status.to_owned();
                self.pending = Some(receiver);
            }
            Err(error) => self.status = format!("Could not start a downloader worker: {error}"),
        }
    }

    fn poll(&mut self) {
        let Some(pending) = &self.pending else { return };
        let outcome = match pending.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("the downloader worker exited unexpectedly"))
            }
        };
        self.pending = None;
        self.status = match outcome {
            Ok(Outcome::Catalog(connection, catalog)) => {
                let count = catalog.mods.len();
                self.connection = Some(connection);
                self.catalog = Some(catalog);
                format!("{count} mods available")
            }
            Ok(Outcome::Installed(result)) => {
                format!(
                    "Installed {} files, preserved {} existing files",
                    result.installed, result.preserved
                )
            }
            Err(error) => format!("{error:#}"),
        };
    }

    fn about_details(&self, root: &std::path::Path) -> [(&str, String); 3] {
        let catalog = self.catalog.as_deref();
        [
            (
                "Mods directory",
                if root.as_os_str().is_empty() {
                    "Not set".into()
                } else {
                    root.display().to_string()
                },
            ),
            (
                "Catalog timestamp",
                catalog.map_or_else(
                    || "No catalog loaded".into(),
                    |catalog| catalog.last_updated.clone(),
                ),
            ),
            (
                "Available mods",
                catalog.map_or(0, |catalog| catalog.mods.len()).to_string(),
            ),
        ]
    }

    fn selected_mod(&self) -> Option<&brahmin_core::manifest::Mod> {
        self.catalog.as_ref()?.mods.get(self.selected)
    }
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("starting the downloader runtime")
}
