use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    time::Duration,
};

use anyhow::{Context, Result};
use brahmin_core::{
    integrity::hash_reader, presentation, release::PackConnection, share_settings::ShareAccess,
    startup,
};
use eframe::egui;

use crate::{
    pack_check::{self, InstallMode, InstallOffer},
    pack_config,
    pack_install::{self, ConfigPolicy, ConfigReview},
    storefront::{self, Game},
};

pub fn run(pack: String, key: String, app_data: PathBuf) -> Result<()> {
    launch(pack, key, pack_check::share_access(), app_data, None)
}

pub fn run_desktop(directory: PathBuf) -> Result<()> {
    std::fs::create_dir_all(&directory)?;
    let saved = directory.join("live-pack.json");
    let connection = match std::fs::read(&saved) {
        Ok(bytes) => serde_json::from_slice::<PackConnection>(&bytes)
            .ok()
            .filter(|connection| connection.validate().is_ok()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).context("reading the saved live pack setup"),
    };
    if let Some(connection) = connection {
        let app_data = connection_state(&directory, &connection)?;
        let access = connection.access();
        launch(
            connection.pack_id,
            connection.public_key,
            access,
            app_data,
            Some(saved),
        )
    } else {
        launch(
            String::new(),
            String::new(),
            ShareAccess::default(),
            directory,
            Some(saved),
        )
    }
}

fn connection_state(directory: &Path, connection: &PackConnection) -> Result<PathBuf> {
    let identity = serde_json::to_vec(&(
        &connection.pack_id,
        connection.public_key.to_ascii_lowercase(),
    ))?;
    let (hash, _) = hash_reader(identity.as_slice())?;
    Ok(directory.join(hash))
}

fn saved_choices(app_data: &Path) -> Result<BTreeSet<String>> {
    match std::fs::read(app_data.join("nsfw-choices.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).context("reading NSFW choices"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeSet::new()),
        Err(error) => Err(error.into()),
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct InstallFolders {
    game: String,
    documents: String,
}

fn folders_path(connection: Option<&Path>, app_data: &Path) -> PathBuf {
    connection
        .and_then(Path::parent)
        .unwrap_or(app_data)
        .join("install-folders.json")
}

fn launch(
    pack: String,
    key: String,
    access: ShareAccess,
    app_data: PathBuf,
    connection_file: Option<PathBuf>,
) -> Result<()> {
    std::fs::create_dir_all(&app_data)?;
    let games = detected_games();
    let icon = egui::IconData {
        rgba: startup::GUI_LOGO_RGBA.to_vec(),
        width: startup::GUI_LOGO_SIZE as u32,
        height: startup::GUI_LOGO_SIZE as u32,
    };
    let choices = saved_choices(&app_data)?;
    let folders = std::fs::read(folders_path(connection_file.as_deref(), &app_data))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<InstallFolders>(&bytes).ok());
    let folders = folders.unwrap_or_else(|| InstallFolders {
        game: if games.len() == 1 {
            games[0].root.to_string_lossy().into_owned()
        } else {
            String::new()
        },
        documents: detected_documents(&games).unwrap_or_default(),
    });
    let setup = pack.is_empty().then(String::new);
    let status = if setup.is_some() {
        "Set up your live pack."
    } else {
        "Choose your Fallout 76 installation, then check the live pack."
    };
    eframe::run_native(
        "B for Brahmin · Mod Pack",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([660.0, 510.0])
                .with_icon(icon),
            ..Default::default()
        },
        Box::new(move |context| {
            presentation::gui_style(&context.egui_ctx);
            let logo = context.egui_ctx.load_texture(
                "brahmin",
                egui::ColorImage::from_rgba_unmultiplied(
                    [startup::GUI_LOGO_SIZE; 2],
                    startup::GUI_LOGO_RGBA,
                ),
                egui::TextureOptions::LINEAR,
            );
            let rider = eframe::icon_data::from_png_bytes(include_bytes!(
                "../../brahmin-core/assets/brahmin-cargo.png"
            ))
            .ok()
            .map(|art| {
                context.egui_ctx.load_texture(
                    "cargo-rider",
                    egui::ColorImage::from_rgba_unmultiplied(
                        [art.width as usize, art.height as usize],
                        &art.rgba,
                    ),
                    egui::TextureOptions::LINEAR,
                )
            });
            let mut installer = Installer {
                pack,
                key,
                app_data,
                access,
                connection_file,
                setup,
                game: folders.game,
                games,
                documents: folders.documents,
                logo,
                rider,
                herd: presentation::Herd::new(),
                status: status.into(),
                task: None,
                optional: Vec::new(),
                choices,
                preview: None,
                config_review: None,
                install_offer: None,
                configure_game: true,
            };
            if installer.setup.is_none() && installer.has_install_folders() {
                installer.install(None);
            }
            Ok(Box::new(installer))
        }),
    )
    .map_err(|error| anyhow::anyhow!("opening the pack installer: {error}"))
}

struct Installer {
    pack: String,
    key: String,
    app_data: PathBuf,
    access: ShareAccess,
    connection_file: Option<PathBuf>,
    setup: Option<String>,
    game: String,
    games: Vec<Game>,
    documents: String,
    logo: egui::TextureHandle,
    rider: Option<egui::TextureHandle>,
    herd: presentation::Herd,
    status: String,
    task: Option<Receiver<Result<InstallResult>>>,
    install_offer: Option<InstallOffer>,
    preview: Option<pack_config::Preview>,
    config_review: Option<ConfigReview>,
    configure_game: bool,
    optional: Vec<String>,
    choices: BTreeSet<String>,
}

enum InstallResult {
    Preview(InstallOffer),
    Applied(Option<String>),
}

impl Installer {
    fn has_install_folders(&self) -> bool {
        storefront::identify(Path::new(&self.game)).is_some() && !self.documents.trim().is_empty()
    }

    fn choose_folders(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Choose Game Folder…").clicked()
                && let Some(path) = rfd::FileDialog::new().pick_folder()
            {
                self.game = path.to_string_lossy().into_owned();
                if !cfg!(windows)
                    && let Some(path) = linux_documents(&path)
                {
                    self.documents = path.to_string_lossy().into_owned();
                }
                self.install_offer = None;
            }
            if ui.button("Choose Documents Folder…").clicked()
                && let Some(path) = rfd::FileDialog::new().pick_folder()
            {
                self.documents = path.to_string_lossy().into_owned();
                self.install_offer = None;
            }
        });
        ui.small(&self.game);
        ui.small(&self.documents);
    }

    fn save_connection(&mut self, text: &str) -> Result<()> {
        let file = self
            .connection_file
            .as_ref()
            .context("pack setup is embedded")?;
        let connection: PackConnection = serde_json::from_str(text)
            .context("Paste the complete Live Pack Setup copied from Publisher.")?;
        connection.validate()?;
        let directory = connection_state(
            file.parent().context("missing setup directory")?,
            &connection,
        )?;
        std::fs::create_dir_all(&directory)?;
        let choices = saved_choices(&directory)?;
        let json = serde_json::to_vec(&connection)?;
        crate::download::write_json(file, &json, "saving the live pack setup")?;
        self.access = connection.access();
        self.pack = connection.pack_id;
        self.key = connection.public_key;
        self.app_data = directory;
        self.choices = choices;
        self.optional.clear();
        self.install_offer = None;
        self.preview = None;
        self.config_review = None;
        self.status = "Live pack setup saved.".into();
        Ok(())
    }

    fn config(&mut self, action: pack_config::Action, message: &str) {
        self.status = match self.perform(pack_install::Action::Config(action)) {
            Ok(()) => message.into(),
            Err(error) => self.access.redact(&format!("{error:#}")),
        };
    }

    fn perform(&self, action: pack_install::Action<'_>) -> Result<()> {
        let game = storefront::identify(Path::new(&self.game))
            .context("Choose a Fallout 76 installation.")?;
        pack_install::run(&game.root, Path::new(&self.documents), action)
    }

    fn get_preview(&self) -> Result<pack_config::Preview> {
        let (sender, receiver) = mpsc::channel();
        self.perform(pack_install::Action::Config(pack_config::Action::Review(
            sender,
        )))?;
        Ok(receiver.recv()?)
    }

    fn install(&mut self, configs: Option<ConfigPolicy>) {
        let folders = InstallFolders {
            game: self.game.clone(),
            documents: self.documents.clone(),
        };
        if let Err(error) = serde_json::to_vec(&folders)
            .map_err(anyhow::Error::from)
            .and_then(|json| {
                crate::download::write_json(
                    &folders_path(self.connection_file.as_deref(), &self.app_data),
                    &json,
                    "saving Fallout 76 folders",
                )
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
        let approved = self
            .install_offer
            .as_ref()
            .map(|offer| offer.review.clone());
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
        self.status = if configs.is_some() {
            "Checking the review, downloading missing files, and installing…"
        } else {
            "Checking the current release and install folders…"
        }
        .into();
        self.task = Some(receiver);
        std::thread::spawn(move || {
            let result = (|| {
                let game = storefront::identify(&game)
                    .context(
                        "Choose the folder containing Fallout76.exe or Project76_GamePass.exe.",
                    )?
                    .root;
                pack_install::check_game_closed()?;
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
                runtime.block_on(pack_check::run_with_access(
                    (&pack, &key),
                    &base.join("release.json"),
                    Some(&base.join("payloads")),
                    Some((&game, &documents, operation)),
                    Some(&choices),
                    None,
                    &access,
                ))?;
                if !applying {
                    return Ok(InstallResult::Preview(found.recv()?));
                }
                let configure = configure_installed_game(&game, &documents, configure_game);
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

impl eframe::App for Installer {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        if let Some(task) = &self.task {
            match task.try_recv() {
                Ok(result) => {
                    self.status = match result {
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
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.status =
                        "The install worker stopped. Reopen the installer to recover.".into();
                    self.task = None;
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
        presentation::gui_brand(ui, &self.logo, "Mod Pack");
        presentation::gui_status(ui, &mut self.herd, &self.status);
        if let Some(mut setup) = self.setup.take() {
            ui.label("In Publisher, open Mod packs and choose Copy Live Pack Setup.");
            ui.add(
                egui::TextEdit::multiline(&mut setup)
                    .desired_width(f32::INFINITY)
                    .hint_text("Paste Live Pack Setup"),
            );
            if ui
                .add_enabled(
                    !setup.trim().is_empty(),
                    egui::Button::new("Save Live Pack Setup"),
                )
                .clicked()
            {
                if let Err(error) = self.save_connection(&setup) {
                    self.status = self.access.redact(&format!("{error:#}"));
                    self.setup = Some(setup);
                }
            } else if self.pack.is_empty() || !ui.button("Cancel").clicked() {
                self.setup = Some(setup);
            }
            return;
        }
        if self.task.is_some()
            && let Some(rider) = &self.rider
        {
            let width = ui.available_width();
            let artwork = 132.0_f32.min(width);
            let position = ui.input(|input| input.time / 3.0).rem_euclid(2.0);
            let progress = 1.0 - (position - 1.0).abs() as f32;
            ui.horizontal(|ui| {
                ui.add_space((width - artwork) * progress);
                ui.image((rider.id(), egui::vec2(artwork, artwork * 0.65)));
            });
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
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.collapsing("Help with this pack", |ui| {
                for (title, text) in crate::help::PACK {
                    ui.strong(*title);
                    ui.label(*text);
                }
            });
            ui.add_enabled_ui(self.task.is_none(), |ui| {
                let previous_selection = (
                    self.game.clone(),
                    self.documents.clone(),
                    self.choices.clone(),
                );
                ui.strong(&self.pack);
                if self.connection_file.is_some() {
                    if ui.button("Live Pack Setup…").clicked() {
                        self.setup = Some(String::new());
                    }
                    let changed = ui
                        .add(
                            egui::TextEdit::singleline(&mut self.access.password)
                                .password(true)
                                .hint_text("Separate Viewer password, if required"),
                        )
                        .changed();
                    if changed {
                        self.install_offer = None;
                    }
                }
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
                let ready = self.has_install_folders();
                if !ready {
                    ui.label("Choose your Fallout 76 installation and Documents folder.");
                    self.choose_folders(ui);
                }
                if !self.optional.is_empty() {
                    ui.collapsing("Optional NSFW mods", |ui| {
                        for name in &self.optional {
                            let mut selected = self.choices.contains(name);
                            if ui.checkbox(&mut selected, name).changed() {
                                if selected {
                                    self.choices.insert(name.clone());
                                } else {
                                    self.choices.remove(name);
                                }
                            }
                        }
                    });
                }
                if previous_selection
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
                    if !review.up_to_date && review.conflicts.is_empty() {
                        ui.label(format!(
                            "Download {}",
                            brahmin_core::size::format_bytes(offer.download_bytes)
                        ));
                        if review.backup_bytes != 0 {
                            ui.label(format!(
                                "Replacing edited settings may need {} for backups.",
                                brahmin_core::size::format_bytes(review.backup_bytes)
                            ));
                        }
                        ui.checkbox(
                            &mut self.configure_game,
                            "Configure Fallout 76 automatically",
                        );
                        if ui
                            .add_sized([140.0, 34.0], egui::Button::new("Start"))
                            .clicked()
                        {
                            self.install(Some(ConfigPolicy::Review));
                        }
                    }
                }
                if self.install_offer.is_none()
                    && self.task.is_none()
                    && ready
                    && ui.button("Check Current Pack").clicked()
                {
                    self.install(None);
                }
                ui.collapsing("Advanced", |ui| {
                    if ready {
                        self.choose_folders(ui);
                    }
                    let config_name = storefront::identify(Path::new(&self.game))
                        .map_or("Fallout76Custom.ini", |game| game.storefront.config_name());
                    if ui.button("Undo Last Install").clicked() {
                        self.install_offer = None;
                        self.preview = None;
                        match self.perform(pack_install::Action::Undo) {
                            Ok(()) => self.config(
                                pack_config::Action::Snippet,
                                "Pack files restored. Review or apply the config cleanup below.",
                            ),
                            Err(error) => self.status = format!("{error:#}"),
                        }
                    }
                    ui.separator();
                    if ui.button("Copy Ready-to-Paste Config").clicked() {
                        match self.get_preview() {
                            Ok(preview) => {
                                ui.ctx().copy_text(preview.text);
                                self.status =
                                    format!("Config copied. Paste it into {config_name} and save.");
                            }
                            Err(error) => self.status = format!("{error:#}"),
                        }
                    }
                    if ui.button("Preview Config Changes").clicked() {
                        match self.get_preview() {
                            Ok(preview) => self.preview = Some(preview),
                            Err(error) => self.status = format!("{error:#}"),
                        }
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

pub(crate) fn configure_installed_game(
    game: &Path,
    documents: &Path,
    automatic: bool,
) -> Result<()> {
    let action = |action| pack_install::run(game, documents, pack_install::Action::Config(action));
    if automatic {
        let (send, receive) = mpsc::channel();
        action(pack_config::Action::Review(send))?;
        let preview = receive.recv()?;
        action(pack_config::Action::Apply(preview.original_hash))
    } else {
        action(pack_config::Action::Snippet)
    }
}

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
        return storefront::discover(steam, [], []);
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

fn linux_documents(game: &Path) -> Option<PathBuf> {
    let steamapps = game.parent()?.parent()?;
    let documents = steamapps
        .join("compatdata/1151340/pfx/drive_c/users/steamuser/Documents/My Games/Fallout 76");
    documents.is_dir().then_some(documents)
}

fn powershell(script: &str) -> Result<String> {
    anyhow::ensure!(cfg!(windows), "this action requires Windows");
    let result = std::process::Command::new("powershell.exe")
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
