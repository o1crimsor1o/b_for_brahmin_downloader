//! Resolve the executable and user INI for each Fallout 76 storefront.
//!
//! Steam and the Xbox app install Fallout 76 with different executables, folder layouts, and INI
//! names. Other modules use [`Game`] so they do not need to know the difference.
use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path, PathBuf},
};

/// A store that sells Fallout 76 on Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Storefront {
    /// Steam, also under Proton on Linux.
    Steam,
    /// The Xbox app, including Game Pass.
    Xbox,
}

impl Storefront {
    /// Returns the store's name for the installer.
    #[cfg(feature = "gui")]
    pub fn label(self) -> &'static str {
        match self {
            Self::Steam => "Steam",
            Self::Xbox => "Xbox / Game Pass",
        }
    }

    /// Returns the name of the INI file the game reads user settings from.
    pub fn config_name(self) -> &'static str {
        match self {
            Self::Steam => "Fallout76Custom.ini",
            Self::Xbox => "Project76Custom.ini",
        }
    }
}

/// An installed copy of Fallout 76.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    /// Folder with the executable and `Data`.
    pub root: PathBuf,
    /// Store the copy came from.
    pub storefront: Storefront,
}

/// Identifies the game in a folder or in its `Content` folder, where Xbox installs put it. Returns
/// `None` when there is no executable, or when both stores' executables are in one folder.
pub fn identify(root: &Path) -> Option<Game> {
    for directory in [root.to_path_buf(), root.join("Content")] {
        let steam = directory.join("Fallout76.exe").is_file();
        let xbox = directory.join("Project76_GamePass.exe").is_file();
        let storefront = match (steam, xbox) {
            (true, false) => Storefront::Steam,
            (false, true) => Storefront::Xbox,
            _ => continue,
        };
        return Some(Game {
            root: directory,
            storefront,
        });
    }
    None
}

/// Finds installed copies, without duplicates.
///
/// `steam_roots` are Steam's own folders, whose library lists are read too. `drives` are drive
/// roots to check for Xbox installs, and `xbox_locations` are install folders that Windows
/// reported. Unreadable files are skipped.
#[cfg_attr(not(any(feature = "gui", test)), allow(dead_code))]
pub fn discover(
    steam_roots: impl IntoIterator<Item = PathBuf>,
    drives: impl IntoIterator<Item = PathBuf>,
    xbox_locations: impl IntoIterator<Item = PathBuf>,
) -> Vec<Game> {
    let mut candidates = Vec::new();
    for root in steam_roots {
        let mut libraries = vec![root.clone()];
        for path in ["steamapps/libraryfolders.vdf", "config/libraryfolders.vdf"] {
            if let Ok(text) = fs::read_to_string(root.join(path)) {
                libraries.extend(fields(&text).filter_map(|(key, value)| {
                    let path = PathBuf::from(value);
                    (path.is_absolute()
                        && (key.eq_ignore_ascii_case("path")
                            || key.bytes().all(|byte| byte.is_ascii_digit())))
                    .then_some(path)
                }));
            }
        }
        for library in libraries {
            let apps = library.join("steamapps");
            let install = fs::read_to_string(apps.join("appmanifest_1151340.acf"))
                .ok()
                .and_then(|text| {
                    fields(&text).find(|(key, _)| key.eq_ignore_ascii_case("installdir"))
                })
                .map(|(_, value)| value)
                .filter(|name| {
                    let mut parts = Path::new(name).components();
                    matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none()
                });
            candidates.push(
                apps.join("common")
                    .join(install.as_deref().unwrap_or("Fallout76")),
            );
        }
    }
    for drive in drives {
        for suffix in [
            "XboxGames/Fallout 76",
            "XboxGames/Fallout76",
            "Program Files/ModifiableWindowsApps/Fallout76",
            "Program Files/ModifiableWindowsApps/Fallout 76",
        ] {
            candidates.push(drive.join(suffix));
        }
        // Xbox also records the chosen installation directory in a per-volume marker.
        if let Some(base) = gaming_root(&drive) {
            candidates.extend([base.join("Fallout 76"), base.join("Fallout76")]);
        }
    }
    candidates.extend(xbox_locations);
    let mut seen = BTreeSet::new();
    candidates
        .into_iter()
        .filter_map(|root| identify(&root))
        .filter(|game| {
            let root = game
                .root
                .canonicalize()
                .unwrap_or_else(|_| game.root.clone());
            seen.insert(root.to_string_lossy().to_lowercase())
        })
        .collect()
}

/// Reads the Xbox games folder of a drive from its `.GamingRoot` file. The file is `RGBX`, four
/// bytes, and a UTF-16 path relative to the drive.
fn gaming_root(drive: &Path) -> Option<PathBuf> {
    let bytes = fs::read(drive.join(".GamingRoot")).ok()?;
    if bytes.len() > 4096 || bytes.len() < 10 || &bytes[..4] != b"RGBX" {
        return None;
    }
    let path = String::from_utf16(
        &bytes[8..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .take_while(|value| *value != 0)
            .collect::<Vec<_>>(),
    )
    .ok()?;
    let path = Path::new(path.trim_start_matches(['\\', '/']));
    path.components()
        .all(|part| matches!(part, Component::Normal(_)))
        .then(|| drive.join(path))
}

/// Iterates over the quoted key and value pairs of a Steam VDF file. Nesting is ignored, because
/// the needed keys can be told apart without it.
fn fields(text: &str) -> impl Iterator<Item = (String, String)> + '_ {
    text.lines().filter_map(|line| {
        let mut chars = line.trim_start().chars().peekable();
        let mut read = || {
            while chars.peek().is_some_and(|c| c.is_whitespace()) {
                chars.next();
            }
            if chars.next()? != '"' {
                return None;
            }
            let mut value = String::new();
            while let Some(c) = chars.next() {
                match c {
                    '"' => return Some(value),
                    '\\' if matches!(chars.peek(), Some('\\' | '"')) => value.push(chars.next()?),
                    _ => value.push(c),
                }
            }
            None
        };
        Some((read()?, read()?))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Steam game in a second library and an Xbox game on another drive are both found.
    #[test]
    fn finds_steam_library_and_game_pass_on_another_drive() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let steam = temp.path().join("steam");
        let library = temp.path().join("other-library");
        let steam_game = library.join("steamapps/common/Renamed Install");
        let xbox = temp.path().join("secondary-drive");
        let xbox_game = xbox.join("XboxGames/Fallout 76/Content");
        fs::create_dir_all(steam.join("steamapps"))?;
        fs::create_dir_all(&steam_game)?;
        fs::create_dir_all(&xbox_game)?;
        fs::write(
            steam.join("steamapps/libraryfolders.vdf"),
            format!("\"path\" \"{}\"", library.display()),
        )?;
        fs::write(
            library.join("steamapps/appmanifest_1151340.acf"),
            "\"installdir\" \"Renamed Install\"",
        )?;
        fs::write(steam_game.join("Fallout76.exe"), [])?;
        fs::write(xbox_game.join("Project76_GamePass.exe"), [])?;
        let games = discover([steam], [xbox], []);
        assert_eq!(games.len(), 2);
        assert_eq!(games[0].root, steam_game);
        assert_eq!(games[1].root, xbox_game);
        assert_eq!(games[1].storefront.config_name(), "Project76Custom.ini");
        Ok(())
    }
}
