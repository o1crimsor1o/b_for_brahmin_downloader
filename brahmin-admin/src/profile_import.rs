use std::path::Path;

use anyhow::{Context, Result, ensure};
use brahmin_core::catalog::{AdminCatalog, BrahminExport};

use crate::store;

pub struct Proposal {
    original: AdminCatalog,
    catalog: AdminCatalog,
    blocked: bool,
    pub lines: Vec<String>,
}

pub(crate) fn is_pack_draft(document: &serde_json::Value) -> bool {
    document.get("pack_id").is_some() && document.get("files").is_some()
}

impl Proposal {
    pub fn read(catalog_path: &Path, export_path: &Path, root: &Path) -> Result<Self> {
        let document: serde_json::Value =
            store::read_json(export_path).context("Read the saved profile JSON file")?;
        ensure!(
            !is_pack_draft(&document),
            "This JSON is a mod pack draft. To publish the pack, use Manager → Make mod pack → Publish pack. For this screen, export a saved profile from Manager → Profiles → More → Export for Publisher profile import."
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

    pub fn can_apply(&self) -> bool {
        !self.blocked
    }

    pub fn catalog(&self) -> &AdminCatalog {
        &self.catalog
    }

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
