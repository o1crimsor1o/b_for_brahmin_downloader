//! The pack installer window.
//!
//! Opening it checks the live release and shows what would change. The player then starts the
//! download, decides about edited configs if there are any, and the game's INI is updated. Work
//! runs on a worker thread with one task at a time.
//!
//! The state folder holds the last verified release, downloaded payloads, the choice of optional
//! mods, and the chosen folders.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use brahmin_core::{
    integrity::hash_reader, presentation, release::PackConnection, share_settings::ShareAccess,
    startup,
};

use crate::{
    pack_check::{self, InstallMode, InstallOffer, InstallTarget, PackActivity},
    pack_config,
    pack_install::{self, ConfigPolicy, ConfigReview, RunningGameCheck},
    storefront::{self, Game},
};

/// Opens the installer for a pack. An empty `pack` shows where to get an installer.
///
/// # Errors
///
/// Fails when the state folder cannot be used or the window cannot be opened.
pub fn run(pack: String, key: String, app_data: PathBuf) -> Result<()> {
    launch(pack, key, pack_check::share_access(), app_data, None, None)
}

/// Opens the installer in QA mode, which installs one small real file into test folders below
/// `root`.
///
/// # Errors
///
/// Fails when the folders are not a QA set or the window cannot be opened.
pub fn run_qa(pack: String, key: String, root: &Path) -> Result<()> {
    let folders = qa_folders(root)?;
    launch(
        pack,
        key,
        pack_check::share_access(),
        root.join(".brahmin-qa"),
        None,
        Some(folders),
    )
}

/// Returns the QA folders. The empty `Fallout76.exe` proves that this is not a real game.
///
/// # Errors
///
/// Fails when the folders are missing, links, or contain a real executable.
fn qa_folders(root: &Path) -> Result<InstallFolders> {
    let root = std::path::absolute(root)?;
    let game = root.join("Game");
    let documents = root.join("Config");
    let marker = std::fs::symlink_metadata(game.join("Fallout76.exe"))
        .context("extract the QA ZIP so it contains Game/Fallout76.exe")?;
    anyhow::ensure!(
        marker.is_file() && marker.len() == 0 && game.join("Data").is_dir() && documents.is_dir(),
        "Choose the extracted QA folder with an empty Game/Fallout76.exe and Game/Data and Config directories."
    );
    for path in [&game, &documents, &root.join(".brahmin-qa")] {
        match std::fs::symlink_metadata(path) {
            Ok(metadata) => anyhow::ensure!(
                metadata.is_dir() && !metadata.file_type().is_symlink(),
                "QA paths must be ordinary folders: {}",
                path.display()
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(InstallFolders {
        game: game.to_string_lossy().into_owned(),
        documents: documents.to_string_lossy().into_owned(),
    })
}

/// Opens a pack that an earlier version saved. Returns false when there is none or it is invalid.
///
/// # Errors
///
/// Fails when the saved pack cannot be read or the window cannot be opened.
pub fn run_saved_pack(directory: PathBuf) -> Result<bool> {
    let saved = directory.join("live-pack.json");
    let connection = match std::fs::read(&saved) {
        Ok(bytes) => serde_json::from_slice::<PackConnection>(&bytes)
            .ok()
            .filter(|connection| connection.validate().is_ok()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).context("reading the saved live pack setup"),
    };
    let Some(connection) = connection else {
        return Ok(false);
    };
    let app_data = connection_state(&directory, &connection)?;
    let access = connection.access();
    launch(
        connection.pack_id,
        connection.public_key,
        access,
        app_data,
        Some(saved),
        None,
    )?;
    Ok(true)
}

/// Returns the state folder of a saved pack. The link is not part of its name, so the release
/// history is kept when the link changes.
///
/// # Errors
///
/// Fails when hashing fails.
fn connection_state(directory: &Path, connection: &PackConnection) -> Result<PathBuf> {
    let identity = serde_json::to_vec(&(
        &connection.pack_id,
        connection.public_key.to_ascii_lowercase(),
    ))?;
    let (hash, _) = hash_reader(identity.as_slice())?;
    Ok(directory.join(hash))
}

/// Reads the chosen optional mods. A missing file means none.
///
/// # Errors
///
/// Fails when the file cannot be read or is malformed.
fn saved_choices(app_data: &Path) -> Result<BTreeSet<String>> {
    match std::fs::read(app_data.join("nsfw-choices.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).context("reading NSFW choices"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeSet::new()),
        Err(error) => Err(error.into()),
    }
}

/// The chosen folders, as saved between runs.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct InstallFolders {
    /// Game folder.
    game: String,
    /// Documents folder with the game's INI.
    documents: String,
}

/// Returns the file with the chosen folders. Saved packs share one, beside the saved connection.
fn folders_path(connection: Option<&Path>, app_data: &Path) -> PathBuf {
    connection
        .and_then(Path::parent)
        .unwrap_or(app_data)
        .join("install-folders.json")
}

/// Opens the window. `connection_file` is the saved pack's file, and `initial_folders` turns on QA
/// mode.
///
/// # Errors
///
/// Fails when the state folder cannot be used or the window cannot be opened.
fn launch(
    pack: String,
    key: String,
    access: ShareAccess,
    app_data: PathBuf,
    connection_file: Option<PathBuf>,
    initial_folders: Option<InstallFolders>,
) -> Result<()> {
    std::fs::create_dir_all(&app_data)?;
    let icon = egui::IconData {
        rgba: startup::GUI_LOGO_RGBA.to_vec(),
        width: startup::GUI_LOGO_SIZE as u32,
        height: startup::GUI_LOGO_SIZE as u32,
    };
    let choices = saved_choices(&app_data)?;
    let folders_file = folders_path(connection_file.as_deref(), &app_data);
    crate::window::run(
        "B for Brahmin · Mod Pack",
        egui::ViewportBuilder::default()
            .with_inner_size([660.0, 510.0])
            .with_icon(icon),
        move |context| {
            installer_style(context);
            let logo = context.load_texture(
                "brahmin",
                egui::ColorImage::from_rgba_unmultiplied(
                    [startup::GUI_LOGO_SIZE; 2],
                    startup::GUI_LOGO_RGBA,
                ),
                egui::TextureOptions::LINEAR,
            );
            let detection = if pack.is_empty() || initial_folders.is_some() {
                None
            } else {
                Some(detect_install_folders(&folders_file, context)?)
            };
            let qa = initial_folders.is_some();
            let folders = initial_folders.unwrap_or_default();
            let mut installer = Installer {
                pack,
                key,
                app_data,
                access,
                folders_file,
                game: folders.game,
                games: Vec::new(),
                documents: folders.documents,
                detection,
                qa_sample: qa,
                logo,
                herd: presentation::Herd::new(),
                status: "Choose your Fallout 76 folders, then click Start.".into(),
                task: None,
                activity: None,
                checking_options: false,
                optional: Vec::new(),
                choices,
                preview: None,
                config_review: None,
                install_offer: None,
                configure_game: true,
                ignore_running_game: false,
            };
            if qa {
                installer.install(None);
            }
            Ok(installer)
        },
    )
    .map_err(|error| anyhow::anyhow!("opening the pack installer: {error}"))
}

/// Looks for the game on a worker thread. A saved folder wins if it still has the game.
///
/// # Errors
///
/// Fails when the thread cannot be started.
fn detect_install_folders(
    folders_file: &Path,
    context: &egui::Context,
) -> Result<Receiver<(Vec<Game>, InstallFolders)>> {
    let folders_file = folders_file.to_path_buf();
    let context = context.clone();
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("fallout-folder-detection".into())
        .spawn(move || {
            let games = detected_games();
            let folders = std::fs::read(folders_file)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<InstallFolders>(&bytes).ok());
            let folders = folders
                .filter(|saved| storefront::identify(Path::new(&saved.game)).is_some())
                .unwrap_or_else(|| {
                    let selected = if games.len() == 1 {
                        games.first()
                    } else if !cfg!(windows) {
                        let configured = brahmin_core::detection::manager_game_location()
                            .game_dir
                            .and_then(|path| storefront::identify(&path));
                        games
                            .iter()
                            .find(|candidate| configured.as_ref() == Some(*candidate))
                    } else {
                        None
                    };
                    InstallFolders {
                        game: selected.map_or_else(String::new, |game| {
                            game.root.to_string_lossy().into_owned()
                        }),
                        documents: if cfg!(windows) {
                            detected_documents(&games).unwrap_or_default()
                        } else {
                            selected
                                .and_then(|game| linux_documents(&game.root))
                                .map_or_else(String::new, |path| {
                                    path.to_string_lossy().into_owned()
                                })
                        },
                    }
                });
            let _ = sender.send((games, folders));
            context.request_repaint();
        })
        .context("starting Fallout 76 folder detection")?;
    Ok(receiver)
}

/// State of the window.
struct Installer {
    /// Pack ID, or empty when there is no pack.
    pack: String,
    /// Public signing key in hex.
    key: String,
    /// State folder.
    app_data: PathBuf,
    /// Viewer link of the pack.
    access: ShareAccess,
    /// File the chosen folders are saved in.
    folders_file: PathBuf,
    /// Contents of the game folder field.
    game: String,
    /// Installed copies that were found.
    games: Vec<Game>,
    /// The running search for the game.
    detection: Option<Receiver<(Vec<Game>, InstallFolders)>>,
    /// Whether QA mode is on.
    qa_sample: bool,
    /// Contents of the Documents folder field.
    documents: String,
    /// Logo in the header.
    logo: egui::TextureHandle,
    /// Animation at the bottom.
    herd: presentation::Herd,
    /// Status text.
    status: String,
    /// The running task. The window stays open until it ends.
    task: Option<Receiver<Result<InstallResult>>>,
    /// Progress of the running task.
    activity: Option<InstallerActivity>,
    /// Whether the task only looks for the pack, so the folders can be chosen meanwhile.
    checking_options: bool,
    /// Checked pack, ready to install.
    install_offer: Option<InstallOffer>,
    /// Config change waiting for approval.
    preview: Option<pack_config::Preview>,
    /// Edited configs waiting for a decision.
    config_review: Option<ConfigReview>,
    /// Whether to update the game's INI after an install.
    configure_game: bool,
    /// Whether to skip the check for a running game.
    ignore_running_game: bool,
    /// Optional mods the pack offers.
    optional: Vec<String>,
    /// Optional mods the player chose.
    choices: BTreeSet<String>,
}

/// A task's progress, with a speed measured about once a second.
struct InstallerActivity {
    /// Progress and cancellation, shared with the worker.
    shared: Arc<PackActivity>,
    /// Time of the last measurement.
    last_sample: Instant,
    /// Bytes done at that time.
    last_bytes: u64,
    /// Speed between the last two measurements.
    bytes_per_second: Option<u64>,
}

impl InstallerActivity {
    /// Draws the progress and the Abort button.
    fn show(&mut self, ui: &mut egui::Ui) {
        let progress = &self.shared.progress;
        ui.label(egui::RichText::new(progress.description()).strong());
        let (bytes, total) = progress.counts();
        if total > 0 {
            let elapsed = self.last_sample.elapsed().as_secs_f64();
            if elapsed >= 1.0 {
                self.bytes_per_second =
                    Some((bytes.saturating_sub(self.last_bytes) as f64 / elapsed) as u64);
                self.last_sample = Instant::now();
                self.last_bytes = bytes;
            }
            let format = brahmin_core::size::format_bytes;
            ui.add(egui::ProgressBar::new(
                (bytes as f64 / total as f64).min(1.0) as f32,
            ));
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{} of {}", format(bytes.min(total)), format(total)));
                if let Some(rate) = self.bytes_per_second {
                    ui.label(format!("{}/s", format(rate)));
                }
            });
        } else {
            self.last_sample = Instant::now();
            ui.spinner();
        }
        if self.shared.is_aborting() {
            ui.label("Aborting…");
        } else if ui
            .add_enabled(self.shared.can_abort(), egui::Button::new("Abort"))
            .clicked()
        {
            self.shared.request_abort();
        }
    }
}

/// Result of a finished task.
enum InstallResult {
    /// A checked pack.
    Preview(InstallOffer),
    /// Optional mods of a pack that was found before the folders were known.
    Options(Vec<String>),
    /// The files were installed. Contains an error if the INI could not be updated.
    Applied(Option<String>),
    /// A merged INI to review.
    ConfigPreview(pack_config::Preview),
    /// A merged INI for the clipboard, and the status to show.
    CopyConfig(String, String),
    /// An action under Advanced ended. Contains its status or error.
    Message(String),
}

/// The chosen folders, for an action under Advanced.
struct Operation {
    /// Game folder.
    game: PathBuf,
    /// Documents folder with the game's INI.
    documents: PathBuf,
    /// Whether the game has to be closed.
    running_game: RunningGameCheck,
}

impl Operation {
    /// Runs an installer operation.
    ///
    /// # Errors
    ///
    /// Fails when the game is not found or the operation fails.
    fn perform(&self, action: pack_install::Action<'_>) -> Result<()> {
        let game = storefront::identify(&self.game).context("Choose a Fallout 76 installation.")?;
        pack_install::run_with_game_check(&game.root, &self.documents, action, self.running_game)
    }

    /// Returns the INI with the pack's archives merged in.
    ///
    /// # Errors
    ///
    /// Fails for the same reasons as [`Self::perform`].
    fn preview(&self) -> Result<pack_config::Preview> {
        let (sender, receiver) = mpsc::channel();
        self.perform(pack_install::Action::Config(pack_config::Action::Review(
            sender,
        )))?;
        Ok(receiver.recv()?)
    }
}

impl Installer {
    /// Starts showing progress for a new task.
    fn start_activity(&mut self, message: &str) -> Arc<PackActivity> {
        let shared = Arc::new(PackActivity::default());
        shared.progress.set_detail(message.into());
        self.activity = Some(InstallerActivity {
            shared: Arc::clone(&shared),
            last_sample: Instant::now(),
            last_bytes: 0,
            bytes_per_second: None,
        });
        shared
    }

    /// Returns whether the game has to be closed.
    fn running_game_check(&self) -> RunningGameCheck {
        if self.ignore_running_game {
            RunningGameCheck::Ignore
        } else {
            RunningGameCheck::RequireClosed
        }
    }

    /// Returns whether both folders are set and the game was found.
    fn has_install_folders(&self) -> bool {
        storefront::identify(Path::new(&self.game)).is_some() && !self.documents.trim().is_empty()
    }

    /// Draws the folder fields and buttons.
    fn choose_folders(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Choose Fallout 76 Folder…").clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .set_title("Choose the folder containing Fallout 76")
                    .pick_folder()
            {
                self.game = path.to_string_lossy().into_owned();
                if !cfg!(windows)
                    && let Some(path) = linux_documents(&path)
                {
                    self.documents = path.to_string_lossy().into_owned();
                }
                self.install_offer = None;
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.game)
                    .hint_text("Folder containing Fallout76.exe"),
            );
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Choose Config Folder…").clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .set_title("Choose the Fallout 76 Documents folder")
                    .pick_folder()
            {
                self.documents = path.to_string_lossy().into_owned();
                self.install_offer = None;
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.documents)
                    .hint_text("Fallout 76 Documents folder"),
            );
        });
    }

    /// Starts a check that only looks for the pack and its optional mods.
    fn check_options(&mut self) {
        let (sender, receiver) = mpsc::channel();
        let (pack, key, state, access) = (
            self.pack.clone(),
            self.key.clone(),
            self.app_data.join("release.json"),
            self.access.clone(),
        );
        let activity = self.start_activity("Checking the live pack on Proton Drive…");
        self.checking_options = true;
        self.task = Some(receiver);
        std::thread::spawn(move || {
            let result = (|| -> Result<InstallResult> {
                let (send, found) = mpsc::channel();
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(activity.until_aborted(pack_check::run_with_access(
                        (&pack, &key),
                        &state,
                        None,
                        None,
                        None,
                        Some(send),
                        &access,
                    )))?;
                Ok(InstallResult::Options(found.recv()?))
            })();
            let _ = sender.send(result);
        });
    }

    /// Starts an action under Advanced on a worker thread. `status` shows until it ends.
    ///
    /// An error becomes a message, so the checked pack stays ready to install.
    fn start(
        &mut self,
        status: &str,
        work: impl FnOnce(&Operation) -> Result<InstallResult> + Send + 'static,
    ) {
        let operation = Operation {
            game: PathBuf::from(&self.game),
            documents: PathBuf::from(&self.documents),
            running_game: self.running_game_check(),
        };
        let access = self.access.clone();
        let (sender, receiver) = mpsc::channel();
        self.status = status.into();
        self.task = Some(receiver);
        std::thread::spawn(move || {
            let result = work(&operation).unwrap_or_else(|error| {
                InstallResult::Message(access.redact(&format!("{error:#}")))
            });
            let _ = sender.send(Ok(result));
        });
    }

    /// Starts an INI action and shows `message` when it succeeds.
    fn config(&mut self, action: pack_config::Action, message: &'static str) {
        self.start("Working on the game settings…", move |operation| {
            operation.perform(pack_install::Action::Config(action))?;
            Ok(InstallResult::Message(message.into()))
        });
    }

    /// Starts a check when `configs` is `None`, otherwise an install of the approved offer.
    fn install(&mut self, configs: Option<ConfigPolicy>) {
        let folders = InstallFolders {
            game: self.game.clone(),
            documents: self.documents.clone(),
        };
        if let Err(error) = serde_json::to_vec(&folders)
            .map_err(anyhow::Error::from)
            .and_then(|json| {
                crate::download::write_json(&self.folders_file, &json, "saving Fallout 76 folders")
            })
        {
            self.status = format!("{error:#}");
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let (pack, key, base, game, documents) = (
            self.pack.clone(),
            self.key.clone(),
            self.app_data.clone(),
            PathBuf::from(&self.game),
            PathBuf::from(&self.documents),
        );
        let choices = self.choices.clone();
        let access = self.access.clone();
        let configure_game = self.configure_game;
        let qa_sample = self.qa_sample;
        let running_game = self.running_game_check();
        let approved = self
            .install_offer
            .as_ref()
            .map(|offer| offer.review.clone());
        // Choices are saved only with an install. A check can be repeated freely while the player
        // decides.
        if configs.is_some() {
            let save = serde_json::to_vec(&choices)
                .map_err(anyhow::Error::from)
                .and_then(|bytes| {
                    crate::download::write_json(
                        &base.join("nsfw-choices.json"),
                        &bytes,
                        "saving NSFW choices",
                    )
                });
            if let Err(error) = save {
                self.status = format!("{error:#}");
                return;
            }
        } else {
            self.install_offer = None;
        }
        self.preview = None;
        self.config_review = None;
        let activity = self.start_activity("Checking the current release and install folders…");
        self.task = Some(receiver);
        std::thread::spawn(move || {
            let result = (|| {
                let game = storefront::identify(&game)
                    .context(
                        "Choose the folder containing Fallout76.exe or Project76_GamePass.exe.",
                    )?
                    .root;
                running_game.enforce()?;
                std::fs::create_dir_all(&documents)?;
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let (preview, found) = mpsc::channel();
                let applying = configs.is_some();
                let operation = match configs {
                    Some(configs) => InstallMode::Apply {
                        configs,
                        reviewed: Some(
                            approved
                                .as_ref()
                                .context("Check the current pack before installing.")?,
                        ),
                    },
                    None => InstallMode::Preview(preview),
                };
                runtime.block_on(activity.until_aborted(pack_check::run_with_access(
                    (&pack, &key),
                    &base.join("release.json"),
                    Some(&base.join("payloads")),
                    Some(InstallTarget {
                        game: &game,
                        documents: &documents,
                        mode: operation,
                        running_game,
                        activity: Some(&activity),
                        qa_sample,
                        clear_cache: true,
                    }),
                    Some(&choices),
                    None,
                    &access,
                )))?;
                if !applying {
                    return Ok(InstallResult::Preview(found.recv()?));
                }
                activity
                    .progress
                    .set_detail("Applying Fallout 76 settings…".into());
                let configure =
                    configure_installed_game(&game, &documents, configure_game, running_game);
                Ok(InstallResult::Applied(
                    configure
                        .err()
                        .map(|error| access.redact(&format!("{error:#}"))),
                ))
            })();
            let _ = sender.send(result);
        });
    }
}

/// Applies the shared style with brighter text and more spacing.
fn installer_style(ctx: &egui::Context) {
    presentation::gui_style(ctx);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.visuals.override_text_color = Some(egui::Color32::WHITE);
        style.visuals.weak_text_color = Some(egui::Color32::from_gray(210));
        style.spacing.item_spacing.y = 10.0;
    });
}

impl crate::window::App for Installer {
    fn ui(&mut self, ui: &mut egui::Ui) {
        self.show(ui);
    }
}

impl Installer {
    /// Draws the download size and the main button.
    fn show_download_action(&mut self, ui: &mut egui::Ui) {
        let ready = self.has_install_folders();
        let reviewed = self.install_offer.as_ref();
        let start = reviewed
            .is_some_and(|offer| !offer.review.up_to_date && offer.review.conflicts.is_empty());
        if start {
            if let Some(offer) = reviewed {
                ui.label(format!(
                    "Download {}",
                    brahmin_core::size::format_bytes(offer.download_bytes)
                ));
                if offer.review.backup_bytes != 0 {
                    ui.label(format!(
                        "Replacing edited settings may need {} for backups.",
                        brahmin_core::size::format_bytes(offer.review.backup_bytes)
                    ));
                }
            }
            ui.checkbox(
                &mut self.configure_game,
                "Configure Fallout 76 automatically",
            );
        }
        let enabled = ready && (start || reviewed.is_none());
        let label = if ready && reviewed.is_none() {
            "Review pack"
        } else {
            "Start download"
        };
        if ui
            .add_enabled(
                enabled,
                egui::Button::new(label).min_size(egui::vec2(140.0, 34.0)),
            )
            .clicked()
        {
            self.install(start.then_some(ConfigPolicy::Review));
        }
        if !ready {
            ui.label("Select the folder containing Fallout76.exe and a config folder.");
        }
    }

    /// Collects a finished task and draws the window. Closing it is refused while a task runs.
    fn show(&mut self, ui: &mut egui::Ui) {
        if let Some(task) = &self.task {
            match task.try_recv() {
                Ok(result) => {
                    let preview_after_options = matches!(&result, Ok(InstallResult::Options(_)))
                        && self.has_install_folders();
                    self.status = match result {
                        Ok(InstallResult::Options(options)) => {
                            self.optional = options;
                            "Live pack found. Choose the game and config folders.".into()
                        }
                        Ok(InstallResult::Preview(offer)) => {
                            let status = if !offer.review.conflicts.is_empty() {
                                "Resolve the file conflicts before installing."
                            } else if offer.review.up_to_date {
                                "You're up to date."
                            } else {
                                "Review the pack before installing."
                            };
                            self.optional.clone_from(&offer.optional);
                            self.install_offer = Some(offer);
                            status.into()
                        }
                        Ok(InstallResult::Applied(config_error)) => {
                            self.install_offer = None;
                            if let Some(error) = config_error {
                                format!(
                                    "Pack files installed. Setup needs attention: {error}. Open Advanced → Preview Config Changes to retry."
                                )
                            } else if self.configure_game {
                                "Pack installed and game settings updated. You can launch Fallout 76.".into()
                            } else {
                                "Pack files installed. Open Advanced to apply the game settings."
                                    .into()
                            }
                        }
                        Ok(InstallResult::ConfigPreview(preview)) => {
                            self.preview = Some(preview);
                            "Review the game settings under Advanced.".into()
                        }
                        Ok(InstallResult::CopyConfig(text, message)) => {
                            ui.ctx().copy_text(text);
                            message
                        }
                        Ok(InstallResult::Message(message)) => message,
                        Err(error) => match error.downcast::<ConfigReview>() {
                            Ok(review) => {
                                self.config_review = Some(review);
                                "Your edited configs are ready for review.".into()
                            }
                            Err(error) => {
                                self.install_offer = None;
                                self.access.redact(&format!("{error:#}"))
                            }
                        },
                    };
                    self.task = None;
                    self.activity = None;
                    self.checking_options = false;
                    if preview_after_options {
                        self.install(None);
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.status =
                        "The install worker stopped. Reopen the installer to recover.".into();
                    self.task = None;
                    self.activity = None;
                    self.checking_options = false;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ui.ctx().request_repaint_after(Duration::from_millis(100));
                    if ui.ctx().input(|input| input.viewport().close_requested()) {
                        ui.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    }
                }
            }
        }
        egui::Panel::bottom("brahmin_herd")
            .resizable(false)
            .show(ui, |ui| {
                presentation::gui_downloader_herd(ui, &mut self.herd)
            });
        presentation::gui_brand(ui, &self.logo, "Mod Pack");
        if self.pack.is_empty() {
            ui.heading("Open the installer from your pack publisher");
            ui.label("Use the brahmin-pack-installer.exe saved by your publisher.");
            return;
        }
        ui.strong(&self.pack);
        if self.qa_sample {
            ui.label("QA mode downloads one real file from the pack to the scratch folders.");
        }
        if let Some(detection) = &self.detection {
            match detection.try_recv() {
                Ok((games, folders)) => {
                    self.games = games;
                    self.game = folders.game;
                    self.documents = folders.documents;
                    self.detection = None;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ui.spinner();
                    ui.label("Looking for Fallout 76 folders…");
                    return;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.detection = None;
                    self.status = "Choose your Fallout 76 folders manually.".into();
                }
            }
            if self.has_install_folders() {
                self.install(None);
            } else {
                self.check_options();
            }
        }
        let previous_selection = (
            self.game.clone(),
            self.documents.clone(),
            self.choices.clone(),
        );
        ui.add_enabled_ui(
            (self.task.is_none() || self.checking_options) && self.config_review.is_none(),
            |ui| self.choose_folders(ui),
        );
        let game_check_changed = ui
            .add_enabled(
                self.task.is_none() && self.config_review.is_none(),
                egui::Checkbox::new(&mut self.ignore_running_game, "Ignore running Fallout 76 check"),
            )
            .on_hover_text("Use this when another Fallout 76 installation is running. Close the copy in the folder you are updating.")
            .changed();
        if let Some(activity) = &mut self.activity {
            activity.show(ui);
            return;
        }
        ui.label(egui::RichText::new(&self.status).strong());
        if self.task.is_some() {
            ui.spinner();
            return;
        }
        if let Some(review) = &self.config_review {
            ui.label("The pack includes new versions of these configs. Keep your edits or back them up and install the published copies.");
            egui::ScrollArea::vertical()
                .max_height(200.0)
                .show(ui, |ui| {
                    for file in &review.files {
                        let root = match file.root {
                            brahmin_core::pack::InstallRoot::Game => "Game",
                            brahmin_core::pack::InstallRoot::Documents => "Documents",
                        };
                        ui.label(format!("{root} / {}", file.destination));
                    }
                });
            ui.horizontal_wrapped(|ui| {
                if ui.button("Keep My Edits").clicked() {
                    self.install(Some(ConfigPolicy::Keep));
                }
                if ui.button("Replace and Back Up").clicked()
                    && let Some(review) = self.config_review.clone()
                {
                    self.install(Some(ConfigPolicy::Replace(review)));
                }
                if ui.button("Cancel Update").clicked() {
                    self.config_review = None;
                    self.status = "Update cancelled.".into();
                }
            });
            return;
        }
        self.show_download_action(ui);
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.collapsing("Help with this pack", |ui| {
                for (title, text) in crate::help::PACK {
                    ui.strong(*title);
                    ui.label(*text);
                }
            });
            ui.add_enabled_ui(self.task.is_none(), |ui| {
                if self.games.len() > 1 {
                    ui.label("Fallout 76 installation");
                    egui::ComboBox::from_id_salt("detected-storefront")
                        .selected_text(
                            storefront::identify(Path::new(&self.game))
                                .map_or("Choose detected installation", |game| {
                                    game.storefront.label()
                                }),
                        )
                        .show_ui(ui, |ui| {
                            for game in &self.games {
                                let path = game.root.to_string_lossy().into_owned();
                                if ui
                                    .selectable_value(
                                        &mut self.game,
                                        path.clone(),
                                        format!("{} · {path}", game.storefront.label()),
                                    )
                                    .changed()
                                    && !cfg!(windows)
                                {
                                    self.documents = linux_documents(&game.root)
                                        .map_or_else(String::new, |path| {
                                            path.to_string_lossy().into_owned()
                                        });
                                }
                            }
                        });
                }
                if !self.qa_sample && !self.optional.is_empty() {
                    let mut include = self.optional.iter().any(|name| self.choices.contains(name));
                    if ui
                        .checkbox(&mut include, "Include optional NSFW mods")
                        .changed()
                    {
                        self.choices = if include {
                            self.optional.iter().cloned().collect()
                        } else {
                            BTreeSet::new()
                        };
                    }
                }
                if game_check_changed
                    || previous_selection
                        != (
                            self.game.clone(),
                            self.documents.clone(),
                            self.choices.clone(),
                        )
                {
                    self.install_offer = None;
                    if self.has_install_folders() {
                        self.install(None);
                    }
                }
                if let Some(offer) = &self.install_offer {
                    let review = &offer.review;
                    ui.label(match &review.installed {
                        Some(version) => {
                            format!("Installed {version} · Available {}", review.incoming)
                        }
                        None => format!("Available {}", review.incoming),
                    });
                    if !review.conflicts.is_empty() || !review.removals.is_empty() {
                        egui::ScrollArea::vertical()
                            .max_height(120.0)
                            .show(ui, |ui| {
                                for path in &review.conflicts {
                                    ui.label(format!("Conflict · {path}"));
                                }
                                for path in &review.removals {
                                    ui.label(format!("Will remove · {path}"));
                                }
                            });
                    }
                }
                ui.collapsing("Advanced", |ui| {
                    let config_name = storefront::identify(Path::new(&self.game))
                        .map_or("Fallout76Custom.ini", |game| game.storefront.config_name());
                    if ui.button("Undo Last Install").clicked() {
                        self.install_offer = None;
                        self.preview = None;
                        self.start("Undoing the last install…", |operation| {
                            operation.perform(pack_install::Action::Undo)?;
                            operation.perform(pack_install::Action::Config(
                                pack_config::Action::Snippet,
                            ))?;
                            Ok(InstallResult::Message(
                                "Pack files restored. Review or apply the config cleanup below."
                                    .into(),
                            ))
                        });
                    }
                    ui.separator();
                    if ui.button("Copy Ready-to-Paste Config").clicked() {
                        let message =
                            format!("Config copied. Paste it into {config_name} and save.");
                        self.start("Reading the game settings…", move |operation| {
                            Ok(InstallResult::CopyConfig(
                                operation.preview()?.text,
                                message,
                            ))
                        });
                    }
                    if ui.button("Preview Config Changes").clicked() {
                        self.start("Reading the game settings…", |operation| {
                            operation.preview().map(InstallResult::ConfigPreview)
                        });
                    }
                    if ui.button("Check My Config").clicked() {
                        self.config(pack_config::Action::Check, "Config verified.");
                    }
                    if ui.button(format!("Open {config_name}")).clicked()
                        && let Err(error) = open_config(Path::new(&self.documents), config_name)
                    {
                        self.status = format!("{error:#}");
                    }
                    if let Some(preview) = &mut self.preview {
                        ui.label("Review the merged config. Saving backs up your current file.");
                        egui::ScrollArea::vertical()
                            .max_height(130.0)
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(&mut preview.text.as_str())
                                        .code_editor(),
                                );
                            });
                        if ui.button("Confirm and Save").clicked() {
                            let hash = preview.original_hash.clone();
                            self.preview = None;
                            self.config(
                                pack_config::Action::Apply(hash),
                                "Config saved. Click Check My Config to verify it.",
                            );
                        } else if ui.button("Cancel").clicked() {
                            self.preview = None;
                        }
                    }
                });
            });
        });
    }
}

/// Updates the INI after an install, or with `automatic` false only writes the settings to a file
/// for editing by hand.
///
/// # Errors
///
/// Fails when the INI cannot be read, merged, or written.
pub(crate) fn configure_installed_game(
    game: &Path,
    documents: &Path,
    automatic: bool,
    running_game: RunningGameCheck,
) -> Result<()> {
    let action = |action| {
        pack_install::run_with_game_check(
            game,
            documents,
            pack_install::Action::Config(action),
            running_game,
        )
    };
    if automatic {
        let (send, receive) = mpsc::channel();
        action(pack_config::Action::Review(send))?;
        let preview = receive.recv()?;
        action(pack_config::Action::Apply(preview.original_hash))
    } else {
        action(pack_config::Action::Snippet)
    }
}

/// Finds installed copies of the game.
fn detected_games() -> Vec<Game> {
    if !cfg!(windows) {
        let steam = std::env::var_os("HOME").into_iter().flat_map(|home| {
            let home = PathBuf::from(home);
            [
                home.join(".local/share/Steam"),
                home.join(".steam/steam"),
                home.join(".var/app/com.valvesoftware.Steam/data/Steam"),
            ]
        });
        let manager = brahmin_core::detection::manager_game_location();
        return storefront::discover(steam, [], manager.game_dir);
    }
    let steam = powershell(r#"
$keys=@('HKCU:\Software\Valve\Steam','HKLM:\Software\WOW6432Node\Valve\Steam','HKLM:\Software\Valve\Steam');
foreach($key in $keys) { $entry=Get-ItemProperty $key -ErrorAction SilentlyContinue; if($entry){$entry.SteamPath; $entry.InstallPath} }
"#).unwrap_or_default();
    let steam = steam
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(PathBuf::from)
        .chain(std::env::var_os("ProgramFiles(x86)").map(|path| PathBuf::from(path).join("Steam")));
    let drives = powershell("Get-PSDrive -PSProvider FileSystem | ForEach-Object { $_.Root }")
        .unwrap_or_default();
    let locations = powershell("Get-AppxPackage -Name 'BethesdaSoftworks.Fallout76-PC*' | ForEach-Object { $_.InstallLocation }").unwrap_or_default();
    storefront::discover(
        steam,
        drives
            .lines()
            .map(str::trim)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute()),
        locations
            .lines()
            .map(str::trim)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute()),
    )
}

/// Returns the game's Documents folder, or `None` when it cannot be determined.
fn detected_documents(games: &[Game]) -> Option<String> {
    if !cfg!(windows) {
        let [game] = games else { return None };
        return linux_documents(&game.root).map(|path| path.to_string_lossy().into_owned());
    }
    let output = powershell("[Environment]::GetFolderPath('MyDocuments')").ok()?;
    let folder = output.trim();
    if folder.is_empty() {
        return None;
    }
    Some(
        Path::new(folder)
            .join("My Games/Fallout 76")
            .to_string_lossy()
            .into_owned(),
    )
}

/// Returns the Documents folder inside a game's Wine prefix. Uses the prefix saved by Manager for
/// this game, else the one Steam made.
fn linux_documents(game: &Path) -> Option<PathBuf> {
    let manager = brahmin_core::detection::manager_game_location();
    let manager_prefix = manager
        .game_dir
        .and_then(|path| path.canonicalize().ok())
        .zip(game.canonicalize().ok())
        .filter(|(saved, selected)| saved == selected)
        .and(manager.prefix);
    let steam_prefix = game
        .parent()
        .and_then(Path::parent)
        .map(|root| root.join("compatdata/1151340/pfx"));
    manager_prefix
        .into_iter()
        .chain(steam_prefix)
        .find_map(prefix_documents)
}

/// Finds the game's Documents folder in a Wine prefix. Returns `None` when several users have one,
/// because the right one is unknown.
fn prefix_documents(prefix: PathBuf) -> Option<PathBuf> {
    let direct = prefix.join("Documents/My Games/Fallout 76");
    if direct.is_dir() {
        return Some(direct);
    }
    let users = prefix.join("drive_c/users");
    let steamuser = users.join("steamuser/Documents/My Games/Fallout 76");
    if steamuser.is_dir() {
        return Some(steamuser);
    }
    let mut candidates: Vec<_> = std::fs::read_dir(users)
        .ok()?
        .flatten()
        .map(|user| user.path().join("Documents/My Games/Fallout 76"))
        .filter(|path| path.is_dir())
        .collect();
    candidates.sort();
    let [directory] = candidates.as_slice() else {
        return None;
    };
    Some(directory.clone())
}

/// Runs a PowerShell script without a window and returns its output.
///
/// # Errors
///
/// Fails on other systems, or when the script fails.
fn powershell(script: &str) -> Result<String> {
    anyhow::ensure!(cfg!(windows), "this action requires Windows");
    let mut command = std::process::Command::new("powershell.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    let result = command
        .args([
            "-NoProfile",
            "-STA",
            "-Command",
            &format!("[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; {script}"),
        ])
        .output()
        .context("starting Windows PowerShell")?;
    anyhow::ensure!(result.status.success(), "Windows could not open the dialog");
    Ok(String::from_utf8_lossy(&result.stdout).into_owned())
}

/// Opens the INI in a text editor, creating it if needed.
///
/// # Errors
///
/// Fails when the file or the editor cannot be opened.
fn open_config(documents: &Path, config_name: &str) -> Result<()> {
    let path = documents.join(config_name);
    crate::download::existing_regular_file(&path)?;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)?;
    let editor = if cfg!(windows) {
        "notepad.exe"
    } else {
        "xdg-open"
    };
    std::process::Command::new(editor)
        .arg(path)
        .spawn()
        .with_context(|| format!("opening {config_name}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use brahmin_core::release::SignedRelease;

    /// QA mode refuses a folder with a real game executable.
    #[test]
    fn qa_folders_require_a_scratch_game_marker() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let game = fixture.path().join("Game");
        let config = fixture.path().join("Config");
        std::fs::create_dir_all(game.join("Data"))?;
        std::fs::create_dir(&config)?;
        let marker = game.join("Fallout76.exe");
        std::fs::write(&marker, b"real executable")?;
        assert!(qa_folders(fixture.path()).is_err());

        std::fs::write(&marker, [])?;
        let folders = qa_folders(fixture.path())?;
        assert_eq!(Path::new(&folders.game), game);
        assert_eq!(Path::new(&folders.documents), config);
        Ok(())
    }

    /// Looking for a saved pack finds none on a new system and creates nothing.
    #[test]
    fn missing_saved_pack_leaves_startup_free_to_open_the_catalog() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let pack_dir = temporary.path().join("pack");
        assert!(!run_saved_pack(pack_dir.clone())?);
        assert!(!pack_dir.exists());
        Ok(())
    }

    /// The folder buttons, the Abort button, and the progress are drawn while a download runs.
    #[test]
    fn folder_buttons_are_visible_while_the_live_pack_is_loading() -> Result<()> {
        /// Collects the text in a drawn shape.
        fn collect_text(shape: &egui::Shape, labels: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => labels.push(text.galley.job.text.clone()),
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect_text(shape, labels);
                    }
                }
                _ => {}
            }
        }

        let context = egui::Context::default();
        installer_style(&context);
        let logo = context.load_texture(
            "test",
            egui::ColorImage::filled([1, 1], egui::Color32::WHITE),
            egui::TextureOptions::NEAREST,
        );
        let (_sender, task) = mpsc::channel();
        let directory = tempfile::tempdir()?;
        let mut installer = Installer {
            pack: "fixture".into(),
            key: String::new(),
            app_data: directory.path().into(),
            access: ShareAccess::default(),
            folders_file: directory.path().join("folders.json"),
            game: String::new(),
            games: Vec::new(),
            detection: None,
            qa_sample: false,
            documents: String::new(),
            logo,
            herd: presentation::Herd::new(),
            status: "Checking the live pack on Proton Drive…".into(),
            task: Some(task),
            activity: None,
            checking_options: true,
            install_offer: None,
            preview: None,
            config_review: None,
            configure_game: true,
            ignore_running_game: false,
            optional: Vec::new(),
            choices: BTreeSet::new(),
        };
        let activity = installer.start_activity("Downloading Data/example.ba2");
        activity.progress.start_total(16);
        activity.progress.add_transferred(4);
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(660.0, 510.0),
                )),
                ..Default::default()
            },
            |ui| installer.show(ui),
        );
        output.textures_delta.clear();
        let mut labels = Vec::new();
        for shape in output.shapes {
            collect_text(&shape.shape, &mut labels);
        }
        assert!(
            labels
                .iter()
                .any(|label| label == "Choose Fallout 76 Folder…")
        );
        assert!(labels.iter().any(|label| label == "Choose Config Folder…"));
        assert!(
            labels
                .iter()
                .any(|label| label == "Ignore running Fallout 76 check")
        );
        assert!(labels.iter().any(|label| label == "Abort"));
        assert!(labels.iter().any(|label| label == "4 B of 16 B"));
        Ok(())
    }

    /// The installer uses bright text on a dark background.
    #[test]
    fn installer_theme_keeps_primary_and_secondary_text_bright() {
        let context = egui::Context::default();
        installer_style(&context);
        let visuals = &context.style_of(egui::Theme::Dark).visuals;
        assert!(visuals.dark_mode);
        assert_eq!(visuals.text_color(), egui::Color32::WHITE);
        assert_eq!(visuals.weak_text_color(), egui::Color32::from_gray(210));
        assert!(visuals.panel_fill.r() < 48);
    }

    /// The Documents folder is found for a Wine user other than `steamuser`.
    #[test]
    fn detects_linux_configs_for_a_nondefault_proton_user() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let docs = temp
            .path()
            .join("drive_c/users/player/Documents/My Games/Fallout 76");
        std::fs::create_dir_all(&docs)?;
        assert_eq!(prefix_documents(temp.path().to_path_buf()), Some(docs));
        Ok(())
    }

    /// A saved pack keeps its release state when its link changes, but not when its key does.
    #[test]
    fn live_pack_setup_round_trips_and_keeps_release_state_when_link_changes() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let connection = PackConnection {
            pack_id: "fixture".into(),
            public_key: SignedRelease::public_key_for_seed(&[7; 32]),
            viewer_link: "https://drive.proton.me/urls/TESTTOKEN#secret".into(),
        };
        let json = serde_json::to_string(&connection)?;
        let mut imported: PackConnection = serde_json::from_str(&json)?;
        imported.validate()?;
        let state = connection_state(directory.path(), &imported)?;
        imported.viewer_link = "https://drive.proton.me/urls/NEWTOKEN#newsecret".into();
        assert_eq!(state, connection_state(directory.path(), &imported)?);
        imported.public_key = SignedRelease::public_key_for_seed(&[8; 32]);
        assert_ne!(state, connection_state(directory.path(), &imported)?);
        imported.viewer_link = "https://example.com/not-a-viewer-link".into();
        assert!(imported.validate().is_err());
        Ok(())
    }
}
