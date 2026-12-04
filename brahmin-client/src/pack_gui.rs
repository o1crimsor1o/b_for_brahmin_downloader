use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    time::Duration,
};

use anyhow::{Context, Result};
use brahmin_core::{presentation, startup};
use eframe::egui;

use crate::{
    pack_check::{self, InstallMode, InstallOffer},
    pack_config,
    pack_install::{self, ConfigPolicy, ConfigReview},
    storefront::{self, Game},
};

pub fn run(pack: String, key: String, app_data: PathBuf) -> Result<()> {
    std::fs::create_dir_all(&app_data)?;
    let games = detected_games();
    let icon = egui::IconData {
        rgba: startup::GUI_LOGO_RGBA.to_vec(),
        width: startup::GUI_LOGO_SIZE as u32,
        height: startup::GUI_LOGO_SIZE as u32,
    };
    let choices = match std::fs::read(app_data.join("nsfw-choices.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).context("reading NSFW choices")?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeSet::new(),
        Err(error) => return Err(error.into()),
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
            Ok(Box::new(Installer {
                pack,
                key,
                app_data,
                game: if games.len() == 1 {
                    games[0].root.to_string_lossy().into_owned()
                } else {
                    String::new()
                },
                games,
                documents: detected_documents().unwrap_or_default(),
                logo,
                rider,
                herd: presentation::Herd::new(),
                status: "Choose your Fallout 76 installation.".into(),
                task: None,
                optional: Vec::new(),
                choices,
                review: None,
                preview: None,
                config_review: None,
                install_offer: None,
            }))
        }),
    )
    .map_err(|error| anyhow::anyhow!("opening the pack installer: {error}"))
}

struct Installer {
    pack: String,
    key: String,
    app_data: PathBuf,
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
    optional: Vec<String>,
    choices: BTreeSet<String>,
    review: Option<Receiver<Result<Vec<String>>>>,
}

enum InstallResult {
    Preview(InstallOffer),
    Applied,
}

impl Installer {
    fn config(&mut self, action: pack_config::Action, message: &str) {
        self.status = match self.perform(pack_install::Action::Config(action)) {
            Ok(()) => message.into(),
            Err(error) => pack_check::share_access().redact(&format!("{error:#}")),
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

    fn review_optional(&mut self) {
        let (sender, receiver) = mpsc::channel();
        let (pack, key, state) = (
            self.pack.clone(),
            self.key.clone(),
            self.app_data.join("release.json"),
        );
        self.review = Some(receiver);
        self.status = "Checking for optional mods…".into();
        std::thread::spawn(move || {
            let result = (|| {
                let (options, found) = mpsc::channel();
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                runtime.block_on(crate::pack_check::run(
                    &pack,
                    &key,
                    &state,
                    None,
                    None,
                    None,
                    Some(options),
                ))?;
                Ok(found.recv()?)
            })();
            let _ = sender.send(result);
        });
    }

    fn install(&mut self, configs: Option<ConfigPolicy>) {
        let (sender, receiver) = mpsc::channel();
        let (pack, key, base, game, documents) = (
            self.pack.clone(),
            self.key.clone(),
            self.app_data.clone(),
            PathBuf::from(&self.game),
            PathBuf::from(&self.documents),
        );
        let choices = self.choices.clone();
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
                runtime.block_on(pack_check::run(
                    &pack,
                    &key,
                    &base.join("release.json"),
                    Some(&base.join("payloads")),
                    Some((&game, &documents, operation)),
                    Some(&choices),
                    None,
                ))?;
                if !applying {
                    return Ok(InstallResult::Preview(found.recv()?));
                }
                pack_install::run(
                    &game,
                    &documents,
                    pack_install::Action::Config(pack_config::Action::Snippet),
                )?;
                Ok(InstallResult::Applied)
            })();
            let _ = sender.send(result);
        });
    }
}

impl eframe::App for Installer {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        if let Some(review) = &self.review {
            match review.try_recv() {
                Ok(result) => {
                    self.status = match result {
                        Ok(optional) => {
                            self.optional = optional;
                            if self.optional.is_empty() {
                                "This release has no optional NSFW mods.".into()
                            } else {
                                "Choose any optional NSFW mods to install.".into()
                            }
                        }
                        Err(error) => pack_check::share_access().redact(&format!("{error:#}")),
                    };
                    self.review = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.status = "The optional mod check stopped.".into();
                    self.review = None;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ui.ctx().request_repaint_after(Duration::from_millis(100))
                }
            }
        }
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
                            self.install_offer = Some(offer);
                            status.into()
                        }
                        Ok(InstallResult::Applied) => {
                            self.install_offer = None;
                            "Files installed. Configure Fallout 76 before playing.".into()
                        }
                        Err(error) => match error.downcast::<ConfigReview>() {
                            Ok(review) => {
                                self.config_review = Some(review);
                                "Your edited configs are ready for review.".into()
                            }
                            Err(error) => {
                                self.install_offer = None;
                                pack_check::share_access().redact(&format!("{error:#}"))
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
            ui.add_enabled_ui(self.task.is_none() && self.review.is_none(), |ui| {
                let previous_selection = (
                    self.game.clone(),
                    self.documents.clone(),
                    self.choices.clone(),
                );
                ui.label("Fallout 76 game folder");
                if !self.games.is_empty() {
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
                                ui.selectable_value(
                                    &mut self.game,
                                    path.clone(),
                                    format!("{} · {path}", game.storefront.label()),
                                );
                            }
                        });
                }
                ui.text_edit_singleline(&mut self.game);
                let config_name = storefront::identify(Path::new(&self.game))
                    .map_or("Fallout76Custom.ini", |game| game.storefront.config_name());
                if cfg!(windows) && ui.button("Choose Game Folder").clicked() {
                    match choose_game_folder() {
                        Ok(Some(path)) => self.game = path,
                        Ok(None) => {}
                        Err(error) => self.status = format!("{error:#}"),
                    }
                }
                ui.label("Fallout 76 Documents folder");
                ui.text_edit_singleline(&mut self.documents);
                if ui
                    .add_enabled(
                        !self.game.is_empty() && !self.documents.is_empty(),
                        egui::Button::new("Check Current Pack"),
                    )
                    .clicked()
                {
                    self.install(None);
                }
                if ui.button("Review optional NSFW mods").clicked() {
                    self.review_optional();
                }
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
                if previous_selection
                    != (
                        self.game.clone(),
                        self.documents.clone(),
                        self.choices.clone(),
                    )
                {
                    self.install_offer = None;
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
                        let label = if review.installed.is_some() {
                            "Update Pack"
                        } else {
                            "Install Current Pack"
                        };
                        if ui.button(label).clicked() {
                            self.install(Some(ConfigPolicy::Review));
                        }
                    }
                }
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
                if cfg!(windows)
                    && ui.button(format!("Open {config_name}")).clicked()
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
                                egui::TextEdit::multiline(&mut preview.text.as_str()).code_editor(),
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
    }
}

fn detected_games() -> Vec<Game> {
    if !cfg!(windows) {
        return Vec::new();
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

fn detected_documents() -> Option<String> {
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

fn choose_game_folder() -> Result<Option<String>> {
    let output = powershell(
        "Add-Type -AssemblyName System.Windows.Forms; $d=New-Object System.Windows.Forms.FolderBrowserDialog; $d.Description='Select the Fallout 76 installation folder'; if ($d.ShowDialog() -eq 'OK') { $d.SelectedPath }",
    )?;
    Ok((!output.trim().is_empty()).then(|| output.trim().to_owned()))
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
    std::process::Command::new("notepad.exe")
        .arg(path)
        .spawn()
        .with_context(|| format!("opening {config_name}"))?;
    Ok(())
}
