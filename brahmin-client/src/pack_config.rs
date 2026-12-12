//! Archive settings in the game's INI.
//!
//! Fallout 76 loads an archive only if it is listed under `[Archive]` in the custom INI. This
//! module merges a pack's archives into that list and leaves everything else in the file alone.
//!
//! A change is previewed first. The preview returns a hash of the current and new text, and
//! applying requires that hash, so only reviewed text is written.

use anyhow::{Result, ensure};
use brahmin_core::pack::ArchiveLists;

#[cfg(any(feature = "gui", test))]
use std::sync::mpsc::Sender;
use std::{fs, io::Read, path::Path};

use crate::download::{existing_regular_file, write_json};
use brahmin_core::integrity::hash_reader;

/// What to do with the archive settings.
pub enum Action {
    /// Writes the pack's settings to `EDIT_ME_ModPack_Archive.ini` for editing by hand.
    Snippet,
    /// Prints the merged INI and the token `Apply` expects.
    Preview,
    /// Sends the merged INI and its hash to the GUI.
    #[cfg(any(feature = "gui", test))]
    Review(Sender<Preview>),
    /// Saves the merged INI if its hash still equals this one.
    Apply(String),
    /// Checks that the INI already has the merged settings.
    Check,
}

/// A merged INI to review.
#[cfg(any(feature = "gui", test))]
pub struct Preview {
    /// Hash of the current and merged text, which [`Action::Apply`] expects.
    pub original_hash: String,
    /// The merged INI.
    pub text: String,
}

/// Runs an action on the INI `config_name` in `documents`.
///
/// `prior` lists every archive the pack ever added, so old ones can be removed. `next` is the
/// installed pack, or `None` when no pack is installed. Applying saves the current file as
/// `<name>.brahmin-backup`, replacing an earlier backup. The first time, it also saves
/// `<name>.brahmin-original`, which is never replaced.
///
/// # Errors
///
/// Fails when the INI cannot be read or merged, the reviewed hash does not match, the check finds a
/// difference, or a file cannot be written.
pub fn run(
    documents: &Path,
    config_name: &str,
    prior: &ArchiveLists,
    next: Option<&ArchiveLists>,
    action: Action,
) -> Result<()> {
    let empty = ArchiveLists::default();
    let selected = next.unwrap_or(&empty);
    if matches!(action, Action::Snippet) {
        let snippet = documents.join("EDIT_ME_ModPack_Archive.ini");
        existing_regular_file(&snippet)?;
        let text = next.map(ArchiveLists::snippet).unwrap_or_default();
        return write_json(&snippet, text.as_bytes(), "writing the archive snippet");
    }
    let path = documents.join(config_name);
    let exists = existing_regular_file(&path)?;
    let original = if exists {
        fs::read_to_string(&path)?
    } else {
        String::new()
    };
    let preview = merge_selection(&original, prior, selected, next.is_some())?;
    let (hash, _) = hash_reader(
        std::io::Cursor::new((original.len() as u64).to_le_bytes())
            .chain(original.as_bytes())
            .chain(preview.as_bytes()),
    )?;
    match action {
        #[cfg(any(feature = "gui", test))]
        Action::Review(sender) => sender.send(Preview {
            original_hash: hash,
            text: preview,
        })?,
        Action::Preview => {
            eprintln!("Reviewed config token: {hash}");
            print!("{preview}");
        }
        Action::Apply(reviewed_hash) => {
            ensure!(
                hash == reviewed_hash,
                "the INI or installed selection changed after review; preview it again"
            );
            if original != preview {
                if exists {
                    let backup = documents.join(format!("{config_name}.brahmin-backup"));
                    let first = documents.join(format!("{config_name}.brahmin-original"));
                    let backed_up = existing_regular_file(&backup)?;
                    if !existing_regular_file(&first)? {
                        // Earlier versions kept only the backup, so that is the oldest copy.
                        let oldest = if backed_up {
                            fs::read(&backup)?
                        } else {
                            original.clone().into_bytes()
                        };
                        write_json(&first, &oldest, "keeping the original INI")?;
                    }
                    write_json(&backup, original.as_bytes(), "backing up the existing INI")?;
                }
                write_json(&path, preview.as_bytes(), &format!("saving {config_name}"))?;
            }
        }
        Action::Check => {
            ensure!(
                archive_values(&original) == archive_values(&preview),
                "archive settings do not match the installed pack; review missing, stale, or out-of-order entries"
            );
            println!("Config verified.");
        }
        Action::Snippet => unreachable!("snippet handled above"),
    }
    Ok(())
}

/// Returns the archive settings in a form that compares equal regardless of letter case and
/// spacing.
fn archive_values(text: &str) -> Vec<(String, String)> {
    let mut archive = false;
    let mut values = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        if let Some(section) = line
            .strip_prefix('[')
            .and_then(|name| name.strip_suffix(']'))
        {
            archive = section.trim().eq_ignore_ascii_case("Archive");
        } else if archive && let Some((key, value)) = line.split_once('=') {
            let key = key.trim().to_ascii_lowercase();
            if matches!(
                key.as_str(),
                "binvalidateolderfiles" | "sresourcearchive2list" | "sresourceindexfilelist"
            ) {
                values.push((
                    key,
                    value
                        .split(',')
                        .map(|name| name.trim().to_ascii_lowercase())
                        .collect::<Vec<_>>()
                        .join(","),
                ));
            }
        }
    }
    values.sort_unstable();
    values
}

/// Prepare an INI preview from the current file and two installed selections.
///
/// # Errors
///
/// Fails when the INI needs a manual edit. See [`merge_selection`].
pub fn merge(text: &str, prior: &ArchiveLists, next: &ArchiveLists) -> Result<String> {
    merge_selection(text, prior, next, true)
}

/// Replaces the pack's archives in an INI and keeps all other lines.
///
/// Archives in `prior` and `next` are removed, then those in `next` are added at the end in order.
/// With `enable` false, no `[Archive]` section or invalidation setting is added. Line endings and a
/// byte order mark are kept.
///
/// # Errors
///
/// Fails when the section or one of its settings is repeated, or an archive list has an inline
/// comment.
fn merge_selection(
    text: &str,
    prior: &ArchiveLists,
    next: &ArchiveLists,
    enable: bool,
) -> Result<String> {
    let newline = if text.contains("\r\n") || text.is_empty() {
        "\r\n"
    } else {
        "\n"
    };
    let (bom, text) = text
        .strip_prefix('\u{feff}')
        .map_or(("", text), |rest| ("\u{feff}", rest));
    let mut lines: Vec<_> = text.lines().map(str::to_owned).collect();
    let sections: Vec<_> = lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| {
            let name = line.trim().strip_prefix('[')?.strip_suffix(']')?;
            Some((index, name.trim().eq_ignore_ascii_case("Archive")))
        })
        .collect();
    let mut archives = sections.iter().filter(|(_, is_archive)| *is_archive);
    let range = match archives.next() {
        Some(&(start, _)) => {
            ensure!(
                archives.next().is_none(),
                "multiple [Archive] sections require a manual edit"
            );
            let end = sections
                .iter()
                .find(|(index, _)| *index > start)
                .map_or(lines.len(), |(index, _)| *index);
            start + 1..end
        }
        None if !enable => return Ok(format!("{bom}{text}")),
        None => {
            if !lines.is_empty() && lines.last().is_some_and(|line| !line.is_empty()) {
                lines.push(String::new());
            }
            lines.push("[Archive]".into());
            lines.len()..lines.len()
        }
    };

    let mut additions = Vec::new();
    for (key, names) in [
        ("bInvalidateOlderFiles", None),
        ("sResourceArchive2List", Some(next.archive2.as_slice())),
        ("sResourceIndexFileList", Some(next.index.as_slice())),
    ] {
        if names.is_none() && !enable {
            continue;
        }
        let mut found = None;
        for index in range.clone() {
            let Some((name, value)) = lines[index].split_once('=') else {
                continue;
            };
            if name.trim().eq_ignore_ascii_case(key) {
                ensure!(
                    found.is_none(),
                    "duplicate {key} lines require a manual edit"
                );
                found = Some((index, value.to_owned()));
            }
        }
        let value = match names {
            None => "1".into(),
            Some(names) => {
                let existing = found.as_ref().map_or("", |(_, value)| value.as_str());
                ensure!(
                    !existing.contains(';'),
                    "inline comments in {key} require a manual edit"
                );
                existing
                    .split(',')
                    .map(str::trim)
                    .filter(|name| {
                        !name.is_empty()
                            && !prior
                                .archive2
                                .iter()
                                .chain(&prior.index)
                                .chain(&next.archive2)
                                .chain(&next.index)
                                .any(|pack| pack.eq_ignore_ascii_case(name))
                    })
                    .chain(names.iter().map(String::as_str))
                    .collect::<Vec<_>>()
                    .join(",")
            }
        };
        if let Some((index, _)) = found {
            lines[index] = format!("{key}={value}");
        } else if !value.is_empty() {
            additions.push(format!("{key}={value}"));
        }
    }
    lines.splice(range.end..range.end, additions);
    Ok(format!("{bom}{}{newline}", lines.join(newline)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the previewed text can be saved, and the original is backed up.
    #[test]
    fn applies_only_reviewed_config_and_backs_up_original() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let ini = folder.path().join("Fallout76Custom.ini");
        let original = "[General]\nSetting=1\n";
        fs::write(&ini, original)?;
        let next = ArchiveLists {
            index: vec!["Pack.ba2".into()],
            ..Default::default()
        };
        let prior = ArchiveLists::default();
        let preview = || -> Result<Preview> {
            let (sender, receiver) = std::sync::mpsc::channel();
            run(
                folder.path(),
                "Fallout76Custom.ini",
                &prior,
                Some(&next),
                Action::Review(sender),
            )?;
            Ok(receiver.recv()?)
        };
        let stale = preview()?;
        assert!(stale.text.contains("sResourceIndexFileList=Pack.ba2"));
        fs::write(&ini, "[General]\nSetting=2\n")?;
        assert!(
            run(
                folder.path(),
                "Fallout76Custom.ini",
                &prior,
                Some(&next),
                Action::Apply(stale.original_hash)
            )
            .is_err()
        );
        fs::write(&ini, original)?;
        let reviewed = preview()?;
        run(
            folder.path(),
            "Fallout76Custom.ini",
            &prior,
            Some(&next),
            Action::Apply(reviewed.original_hash),
        )?;
        assert_eq!(
            fs::read_to_string(folder.path().join("Fallout76Custom.ini.brahmin-backup"))?,
            original
        );
        run(
            folder.path(),
            "Fallout76Custom.ini",
            &prior,
            Some(&next),
            Action::Check,
        )?;
        Ok(())
    }

    /// The player's first INI survives later changes, and an older version's backup counts as it.
    #[test]
    fn keeps_the_original_ini_across_changes() -> Result<()> {
        let name = "Fallout76Custom.ini";
        let apply = |folder: &Path, archive: &str| -> Result<()> {
            let next = ArchiveLists {
                index: vec![archive.into()],
                ..Default::default()
            };
            let prior = ArchiveLists::default();
            let (sender, receiver) = std::sync::mpsc::channel();
            run(folder, name, &prior, Some(&next), Action::Review(sender))?;
            let hash = receiver.recv()?.original_hash;
            run(folder, name, &prior, Some(&next), Action::Apply(hash))
        };

        let folder = tempfile::tempdir()?;
        let original = "[General]\nSetting=1\n";
        fs::write(folder.path().join(name), original)?;
        apply(folder.path(), "One.ba2")?;
        apply(folder.path(), "Two.ba2")?;
        let saved = |folder: &Path, suffix: &str| {
            fs::read_to_string(folder.join(format!("{name}.brahmin-{suffix}")))
        };
        assert_eq!(saved(folder.path(), "original")?, original);
        assert!(saved(folder.path(), "backup")?.contains("One.ba2"));

        let upgraded = tempfile::tempdir()?;
        fs::write(upgraded.path().join(name), "[General]\nSetting=2\n")?;
        fs::write(
            upgraded.path().join(format!("{name}.brahmin-backup")),
            original,
        )?;
        apply(upgraded.path(), "One.ba2")?;
        assert_eq!(saved(upgraded.path(), "original")?, original);
        Ok(())
    }

    /// Other mods' archives stay, old pack archives go, and an archive can move between lists.
    #[test]
    fn preserves_other_archives_and_moves_selected_pack_entries() -> Result<()> {
        let prior = ArchiveLists {
            index: vec!["old.ba2".into(), "moved.ba2".into()],
            archive2: vec![],
        };
        let next = ArchiveLists {
            index: vec!["new.ba2".into()],
            archive2: vec!["moved.ba2".into()],
        };
        let ini = "[Archive]\r\nsResourceIndexFileList=Other.ba2,old.ba2,moved.ba2\r\n[General]\r\nSetting=1\r\n";
        assert_eq!(
            merge(ini, &prior, &next)?,
            "[Archive]\r\nsResourceIndexFileList=Other.ba2,new.ba2\r\nbInvalidateOlderFiles=1\r\nsResourceArchive2List=moved.ba2\r\n[General]\r\nSetting=1\r\n"
        );
        Ok(())
    }
}
