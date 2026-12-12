//! The saved-profile import screen.
//!
//! A profile exported from B for Brahmin Manager becomes mods and one preset in the private
//! catalog. Reading the export only builds a [`Proposal`]. Nothing is saved until
//! [`Proposal::apply`].

use std::path::Path;

use anyhow::{Context, Result, ensure};
use brahmin_core::catalog::{AdminCatalog, BrahminExport};

use crate::{plan, store};

/// A previewed import.
pub struct Proposal {
    /// The catalog the preview was made from.
    original: AdminCatalog,
    /// The catalog as it would be saved.
    catalog: AdminCatalog,
    /// Whether an issue has to be fixed first.
    blocked: bool,
    /// The preview, one line per entry.
    pub lines: Vec<String>,
}

/// Returns whether a JSON document is a mod pack draft and not a profile. Manager exports both as
/// JSON, so they are easily mixed up.
pub(crate) fn is_pack_draft(document: &serde_json::Value) -> bool {
    document.get("pack_id").is_some() && document.get("files").is_some()
}

/// Returns whether a JSON document is a profile export and not a mod pack draft.
pub(crate) fn is_profile(document: &serde_json::Value) -> bool {
    document.get("mods_root_dir").is_some() && document.get("mods").is_some()
}

impl Proposal {
    /// Reads an export and previews its import. `root` is the mods folder that the files are
    /// matched in.
    ///
    /// Missing files, possible duplicates, and colliding files do not fail here. They are listed in
    /// the preview and block [`Self::apply`].
    ///
    /// # Errors
    ///
    /// Fails when a file cannot be read, the JSON is a pack draft, or the export is invalid.
    pub fn read(catalog_path: &Path, export_path: &Path, root: &Path) -> Result<Self> {
        let document: serde_json::Value =
            store::read_json(export_path).context("Read the saved profile JSON file")?;
        ensure!(
            !is_pack_draft(&document),
            "This JSON is a mod pack draft. To publish the pack, open it with Mod packs → Open mod-pack JSON. For this screen, export a saved profile from Manager → Profiles → More → Export for Publisher profile import."
        );
        let export: BrahminExport =
            serde_json::from_value(document).context("Read the saved profile JSON file")?;
        let original = store::load_or_create_catalog(catalog_path)?;
        let mut preview = export.preview_import(&original, Some(root))?;
        let change = export.stage_profile(&mut preview)?;
        let mut lines = vec![
            format!(
                "Preset {} · {} mods · {} added to preset · {} removed from preset",
                change.name,
                change.order.len(),
                change.added.len(),
                change.removed.len()
            ),
            format!(
                "Master catalog · {} new · {} updated · {} unchanged",
                preview.added.len(),
                preview.updated.len(),
                preview.unchanged.len()
            ),
        ];
        if !preview.skipped_disabled.is_empty() {
            lines.push(format!(
                "Skipped {} disabled mods that are not in the catalog",
                preview.skipped_disabled.len()
            ));
        }
        for (id, file) in &preview.dropped_files {
            lines.push(format!(
                "Dropped {file} from {}. It is no longer in the mod library.",
                preview.catalog.mods[id].name
            ));
        }
        for id in &preview.kept_nsfw {
            lines.push(format!(
                "Kept the NSFW mark on {}. Use Edit mod to clear it.",
                preview.catalog.mods[id].name
            ));
        }
        lines.extend(plan::unmarked_nsfw(&preview.catalog));
        let blocked = !preview.missing_files.is_empty() || !preview.match_suggestions.is_empty();
        for (id, file) in &preview.missing_files {
            lines.push(format!("Missing {file} for {id}"));
        }
        for (id, matches) in &preview.match_suggestions {
            lines.push(format!("Possible duplicate {id}: {}", matches.join(", ")));
        }
        for (id, file) in &preview.skipped_archives {
            lines.push(format!("Skipped base archive {file} for {id}"));
        }
        for (source, target) in &preview.matched {
            lines.push(format!("Matched {source} to {target}"));
        }
        let validation = preview.validate_shared_destinations();
        let blocked = blocked || validation.is_err();
        if let Err(error) = validation {
            lines.push(error.to_string());
        }
        for id in &change.removed {
            lines.push(format!(
                "Removed from preset: {}",
                preview.catalog.mods[id].name
            ));
        }
        for (index, id) in change.order.iter().enumerate() {
            let entry = &preview.catalog.mods[id];
            let detail = if entry.shared && entry.files.values().any(|file| file.upload) {
                ""
            } else {
                " (no shared files)"
            };
            lines.push(format!("{}. {}{detail}", index + 1, entry.name));
        }
        Ok(Self {
            original,
            catalog: preview.catalog,
            blocked,
            lines,
        })
    }

    /// Returns whether the import has no unresolved issues.
    pub fn can_apply(&self) -> bool {
        !self.blocked
    }

    /// Returns the catalog as it would be saved.
    pub fn catalog(&self) -> &AdminCatalog {
        &self.catalog
    }

    /// Saves the import and returns the new catalog.
    ///
    /// # Errors
    ///
    /// Fails when issues remain, the catalog changed since the preview, or it cannot be saved.
    pub fn apply(&self, path: &Path) -> Result<AdminCatalog> {
        ensure!(
            self.can_apply(),
            "Resolve the issues in the import preview first."
        );
        let _lock = store::lock_catalog(path)?;
        let current = store::load_or_create_catalog(path)?;
        ensure!(
            current == self.original,
            "The catalog changed. Preview the import again."
        );
        store::save_catalog(path, &self.catalog).context("Save the imported catalog and preset")?;
        Ok(self.catalog.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pack draft under the profile export's file name is still recognised, and no catalog is
    /// created.
    #[test]
    fn identifies_a_pack_draft_even_with_the_profile_export_filename() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let export = directory.path().join("b_for_brahmin_export.json");
        std::fs::write(
            &export,
            r#"{"pack_id":"fallout76","version":"1","files":[]}"#,
        )?;
        let catalog = directory.path().join("admin_catalog.json");

        let result = Proposal::read(&catalog, &export, directory.path());
        assert!(
            matches!(result, Err(error) if error.to_string().contains("This JSON is a mod pack draft"))
        );
        assert!(!catalog.exists());
        Ok(())
    }
}
