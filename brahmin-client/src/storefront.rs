//! Resolve the executable and user INI for each Fallout 76 storefront.
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Storefront {
    Steam,
    Xbox,
}

impl Storefront {
    fn executable_name(self) -> &'static str {
        match self {
            Self::Steam => "Fallout76.exe",
            Self::Xbox => "Project76_GamePass.exe",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Steam => "Steam",
            Self::Xbox => "Xbox / Game Pass",
        }
    }

    pub fn config_name(self) -> &'static str {
        match self {
            Self::Steam => "Fallout76Custom.ini",
            Self::Xbox => "Project76Custom.ini",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub root: PathBuf,
    pub storefront: Storefront,
}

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

fn gaming_root(drive: &Path) -> Option<PathBuf> {
    let bytes = fs::read(drive.join(".GamingRoot")).ok()?;
    if bytes.len() > 4096 || bytes.len() < 10 || &bytes[..4] != b"RGBX" {
        return None;
    }
    let path = String::from_utf16(
        &bytes[8..]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .take_while(|value| *value != 0)
            .collect::<Vec<_>>(),
    )
    .ok()?;
    let path = Path::new(path.trim_start_matches(['\\', '/']));
    path.components()
        .all(|part| matches!(part, Component::Normal(_)))
        .then(|| drive.join(path))
}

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

    #[test]
    fn reads_pe_identity_and_rejects_incomplete_headers() -> anyhow::Result<()> {
        let mut executable = [0; 212];
        executable[..2].copy_from_slice(b"MZ");
        executable[60..64].copy_from_slice(&128_u32.to_le_bytes());
        let pe = &mut executable[128..];
        pe[..4].copy_from_slice(b"PE\0\0");
        pe[8..12].copy_from_slice(&0x1234_5678_u32.to_le_bytes());
        pe[20..22].copy_from_slice(&240_u16.to_le_bytes());
        pe[24..26].copy_from_slice(&0x20b_u16.to_le_bytes());
        pe[80..84].copy_from_slice(&0x8765_4321_u32.to_le_bytes());

        assert_eq!(
            read_pe_identity(std::io::Cursor::new(executable))?,
            (0x1234_5678, 0x8765_4321)
        );
        assert!(read_pe_identity(std::io::Cursor::new(&executable[..211])).is_err());
        Ok(())
    }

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

pub fn resolve_dependencies(
    manifest: brahmin_core::pack::PackManifest,
    game: &Path,
) -> anyhow::Result<brahmin_core::pack::PackManifest> {
    use anyhow::{Context, ensure};
    manifest.validate_xscal_coverage()?;
    if manifest.xscal.is_empty() {
        return Ok(manifest);
    }
    let game =
        identify(game).context("Choose a Fallout 76 installation to check its xScal support.")?;
    let storefront = match game.storefront {
        Storefront::Steam => "steam",
        Storefront::Xbox => "xbox",
    };
    ensure!(
        cfg!(windows),
        "xScal executable version checks require Windows."
    );
    let output = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-Command", "$v=(Get-Item -LiteralPath $env:BRAHMIN_GAME_EXECUTABLE -ErrorAction Stop).VersionInfo; '{0}.{1}.{2}.{3}' -f $v.FileMajorPart,$v.FileMinorPart,$v.FileBuildPart,$v.FilePrivatePart"])
        .env("BRAHMIN_GAME_EXECUTABLE", game.root.join(game.storefront.executable_name()))
        .output()
        .context("reading the Fallout 76 executable version")?;
    ensure!(
        output.status.success(),
        "Could not read the Fallout 76 executable version for xScal."
    );
    manifest.resolve_xscal(storefront, String::from_utf8_lossy(&output.stdout).trim())
}

pub fn executable_identity(game: &Path) -> anyhow::Result<(u32, u32)> {
    use anyhow::Context;
    let game = identify(game).context("Could not identify the Fallout 76 executable")?;
    let path = game.root.join(game.storefront.executable_name());
    read_pe_identity(fs::File::open(&path)?)
        .with_context(|| format!("reading the executable identity from {path:?}"))
}

fn read_pe_identity(mut executable: impl Read + Seek) -> anyhow::Result<(u32, u32)> {
    use anyhow::ensure;
    let mut dos = [0; 64];
    executable.read_exact(&mut dos)?;
    ensure!(&dos[..2] == b"MZ", "expected a Windows executable");
    let pe_offset = u32::from_le_bytes(dos[60..64].try_into()?);
    ensure!(pe_offset >= 64, "invalid PE header offset");
    executable.seek(SeekFrom::Start(pe_offset.into()))?;
    let mut pe = [0; 84];
    executable.read_exact(&mut pe)?;
    let optional_header_size = u16::from_le_bytes(pe[20..22].try_into()?);
    ensure!(
        &pe[..4] == b"PE\0\0"
            && optional_header_size >= 60
            && pe[24..26] == 0x20b_u16.to_le_bytes(),
        "expected a PE32+ executable header"
    );
    Ok((
        u32::from_le_bytes(pe[8..12].try_into()?),
        u32::from_le_bytes(pe[80..84].try_into()?),
    ))
}
