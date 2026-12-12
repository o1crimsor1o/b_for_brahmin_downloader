//! Curated-pack payload identities and incremental upload planning.
//!
//! A pack is one curated set of files installed together, unlike the individual mods in
//! [`crate::manifest`]. Its manifest is immutable and reached through a signed
//! [`crate::release::CurrentRelease`]. Payloads are stored once under their SHA-256, so renames and
//! repeated files cost no upload.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{integrity::is_sha256, manifest::is_relative_path};

/// The folder a pack file's destination is relative to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallRoot {
    /// The Fallout 76 game folder.
    Game,
    /// The `Fallout 76` folder in the user's Documents.
    Documents,
}

/// One installed file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackFile {
    /// Folder the destination is relative to.
    pub root: InstallRoot,
    /// Slash-separated install path.
    pub destination: String,
    /// SHA-256 of the contents, in lowercase hexadecimal.
    pub sha256: String,
    /// Exact size in bytes.
    pub size_bytes: u64,
}

impl PackFile {
    /// Returns the payload's path in the share.
    pub fn payload_path(&self) -> String {
        format!("pack/payloads/{}", self.sha256)
    }
}

/// The wire manifest for the file-transfer prototype.
///
/// Unknown fields are rejected, so an older installer refuses a manifest it does not fully
/// understand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackManifest {
    /// Format version. Only 1 is supported.
    pub schema_version: u32,
    /// Permanent pack ID.
    pub pack_id: String,
    /// Version label shown to players.
    pub version: String,
    /// Every file in the pack, including optional ones.
    pub files: Vec<PackFile>,
    /// Archives to register in the game's INI.
    #[serde(default)]
    pub archives: ArchiveLists,
    /// Game destinations used by each adult-content mod, which players must opt in to.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub nsfw_mods: BTreeMap<String, Vec<String>>,
    /// Game destinations owned by each mod, including shared dependencies.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mod_files: BTreeMap<String, Vec<String>>,
    /// Accepts and ignores the `xscal` field from manifests made before 0.25.1, which unknown-field
    /// rejection would otherwise refuse.
    #[serde(
        default,
        rename = "xscal",
        skip_serializing,
        deserialize_with = "discard_xscal"
    )]
    pub legacy_xscal: (),
}

/// Consumes the old `xscal` value without interpreting it.
///
/// # Errors
///
/// Returns any error from the deserializer.
fn discard_xscal<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<(), D::Error> {
    serde::de::IgnoredAny::deserialize(deserializer).map(drop)
}

/// Archive names for the two INI load lists, in load order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveLists {
    /// Names for `sResourceArchive2List`.
    #[serde(default)]
    pub archive2: Vec<String>,
    /// Names for `sResourceIndexFileList`.
    #[serde(default)]
    pub index: Vec<String>,
}

impl ArchiveLists {
    /// Returns an `[Archive]` section ready to paste into the game's custom INI. Empty lists are
    /// left out, and lines end in CRLF because the file is edited on Windows.
    pub fn snippet(&self) -> String {
        let mut text = String::from("[Archive]\r\nbInvalidateOlderFiles=1\r\n");
        for (key, names) in [
            ("sResourceArchive2List", &self.archive2),
            ("sResourceIndexFileList", &self.index),
        ] {
            if !names.is_empty() {
                text.push_str(&format!("{key}={}\r\n", names.join(",")));
            }
        }
        text
    }
}

impl PackManifest {
    /// Returns the install selection while keeping archive metadata in master order.
    ///
    /// Adult-content mods outside `opted_in` are dropped with the files listed for them in
    /// `nsfw_mods`, except files that an opted-in adult-content mod also lists there. The publisher
    /// must leave files that a standard mod needs out of `nsfw_mods`, as Manager's export does.
    ///
    /// # Errors
    ///
    /// Fails when the manifest is invalid before or after the selection.
    pub fn select(mut self, opted_in: &BTreeSet<String>) -> Result<Self> {
        self.validate()?;
        let mut skipped = BTreeSet::new();
        let mut required = BTreeSet::new();
        for (name, paths) in std::mem::take(&mut self.nsfw_mods) {
            let destinations = paths.into_iter().map(|path| path.to_uppercase());
            if opted_in.contains(&name) {
                required.extend(destinations);
            } else {
                skipped.extend(destinations);
                self.mod_files.remove(&name);
            }
        }
        skipped.retain(|path| !required.contains(path));
        self.files.retain(|file| {
            file.root != InstallRoot::Game || !skipped.contains(&file.destination.to_uppercase())
        });
        self.retain_mod_files(|path| !skipped.contains(&path.to_uppercase()));
        let keep_archive =
            |name: &String| !skipped.contains(&format!("DATA/{}", name.to_uppercase()));
        self.archives.archive2.retain(keep_archive);
        self.archives.index.retain(keep_archive);
        self.validate()?;
        Ok(self)
    }

    /// Drops destinations from mod ownership, along with mods left owning nothing.
    fn retain_mod_files(&mut self, keep: impl Fn(&str) -> bool) {
        self.mod_files.retain(|_, paths| {
            paths.retain(|path| keep(path));
            !paths.is_empty()
        });
    }

    /// Checks every rule the installer relies on.
    ///
    /// # Errors
    ///
    /// Fails when the schema is unsupported, a required field is empty, a file is malformed or
    /// repeated, ownership or adult-content groups name a missing game file, or an archive is
    /// repeated or has no file in `Data`.
    pub fn validate(&self) -> Result<()> {
        ensure!(self.schema_version == 1, "unsupported pack manifest schema");
        ensure!(!self.pack_id.trim().is_empty(), "missing pack ID");
        ensure!(!self.version.trim().is_empty(), "missing pack version");
        plan_payloads(&self.files, &BTreeSet::new(), &BTreeMap::new())?;
        let game_files: BTreeSet<_> = self
            .files
            .iter()
            .filter(|file| file.root == InstallRoot::Game)
            .map(|file| file.destination.to_uppercase())
            .collect();
        for (name, paths) in &self.mod_files {
            ensure!(
                !name.trim().is_empty() && !paths.is_empty(),
                "invalid mod file ownership group"
            );
            let mut destinations = BTreeSet::new();
            for path in paths {
                let destination = path.to_uppercase();
                ensure!(
                    game_files.contains(&destination) && destinations.insert(destination),
                    "{name} must reference distinct existing game files: {path}"
                );
            }
        }
        for (name, paths) in &self.nsfw_mods {
            ensure!(
                !name.trim().is_empty() && !paths.is_empty(),
                "invalid NSFW mod group"
            );
            for path in paths {
                let path = path.to_uppercase();
                ensure!(
                    game_files.contains(&path),
                    "NSFW mod must reference an existing game file: {name}"
                );
            }
        }
        let mut archives = BTreeSet::new();
        for name in self.archives.archive2.iter().chain(&self.archives.index) {
            ensure!(
                !name.contains([',', '/'])
                    && name.trim() == name
                    && name.to_ascii_lowercase().ends_with(".ba2")
                    && is_relative_path(name)
                    && game_files.contains(&format!("DATA/{}", name.to_uppercase())),
                "archive list entry has no matching Data file: {name}"
            );
            ensure!(
                archives.insert(name.to_uppercase()),
                "duplicate archive entry: {name}"
            );
        }
        Ok(())
    }
}

/// Which payloads to upload and which are already in the share. Each distinct payload appears once.
#[derive(Debug, PartialEq, Eq)]
pub struct PayloadPlan<'a> {
    /// Payloads that are new, missing, or unverified.
    pub upload: Vec<&'a PackFile>,
    /// Payloads already verified in the share.
    pub reuse: Vec<&'a PackFile>,
    /// Total size of the payloads to upload.
    pub upload_bytes: u64,
}

/// Splits a pack's payloads into uploads and reusable objects.
///
/// Only objects verified through the Viewer link on an earlier run qualify for
/// reuse. Their current listing must also contain the expected path and size.
///
/// # Errors
///
/// Fails when a destination is unsafe or repeated, a hash is malformed, one payload has two sizes,
/// or the upload total overflows.
pub fn plan_payloads<'a>(
    files: &'a [PackFile],
    verified_hashes: &BTreeSet<String>,
    viewer_sizes: &BTreeMap<String, u64>,
) -> Result<PayloadPlan<'a>> {
    let mut destinations = BTreeSet::new();
    let mut payloads = BTreeMap::new();
    for file in files {
        ensure!(
            is_relative_path(&file.destination),
            "invalid pack destination: {}",
            file.destination
        );
        ensure!(
            is_sha256(&file.sha256) && file.sha256 == file.sha256.to_ascii_lowercase(),
            "invalid payload SHA-256"
        );
        ensure!(
            destinations.insert((file.root, file.destination.to_uppercase())),
            "duplicate pack destination: {}",
            file.destination
        );
        if let Some(previous) = payloads.insert(&file.sha256, file) {
            ensure!(
                previous.size_bytes == file.size_bytes,
                "conflicting sizes for payload {}",
                file.sha256
            );
        }
    }
    let mut plan = PayloadPlan {
        upload: Vec::new(),
        reuse: Vec::new(),
        upload_bytes: 0,
    };
    for file in payloads.into_values() {
        if verified_hashes.contains(&file.sha256)
            && viewer_sizes.get(&file.payload_path()) == Some(&file.size_bytes)
        {
            plan.reuse.push(file);
        } else {
            plan.upload_bytes = plan
                .upload_bytes
                .checked_add(file.size_bytes)
                .ok_or_else(|| anyhow::anyhow!("pack upload size overflow"))?;
            plan.upload.push(file);
        }
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A manifest with the old `xscal` field still parses and keeps every file.
    #[test]
    fn keeps_all_address_libraries_from_a_legacy_manifest() -> Result<()> {
        let steam = "Data/XSCAL/AddressLibrary/steam.bin";
        let xbox = "Data/XSCAL/AddressLibrary/xbox.bin";
        let manifest = PackManifest {
            schema_version: 1,
            pack_id: "fixture".into(),
            version: "1".into(),
            archives: Default::default(),
            nsfw_mods: Default::default(),
            mod_files: BTreeMap::from([
                (
                    "First".into(),
                    ["dxgi.dll", steam, xbox].map(str::to_owned).to_vec(),
                ),
                ("Second".into(), vec!["dxgi.dll".into()]),
            ]),
            files: ["dxgi.dll", steam, xbox]
                .into_iter()
                .map(|destination| PackFile {
                    root: InstallRoot::Game,
                    destination: destination.into(),
                    sha256: "a".repeat(64),
                    size_bytes: 1,
                })
                .collect(),
            legacy_xscal: (),
        };
        let mut wire = serde_json::to_value(&manifest)?;
        wire["xscal"] = serde_json::json!([{"builds": [{"executable_version": "1.2.3.4"}]}]);
        let legacy: PackManifest = serde_json::from_value(wire)?;
        let selected = legacy.select(&BTreeSet::new())?;
        assert_eq!(selected, manifest);
        assert!(serde_json::to_value(&selected)?.get("xscal").is_none());
        assert_eq!(
            selected
                .files
                .iter()
                .map(|file| file.destination.as_str())
                .collect::<Vec<_>>(),
            ["dxgi.dll", steam, xbox]
        );
        Ok(())
    }

    /// Renamed files reuse their payload, and a payload missing from the share uploads once.
    #[test]
    fn reuses_renamed_bytes_and_repairs_missing_shared_payload_once() -> Result<()> {
        let original = PackFile {
            root: InstallRoot::Game,
            destination: "Data/renamed.ba2".into(),
            sha256: "a".repeat(64),
            size_bytes: 100,
        };
        let files = [
            original.clone(),
            PackFile {
                destination: "Data/other.ba2".into(),
                ..original.clone()
            },
            PackFile {
                destination: "Data/mod.json".into(),
                sha256: "b".repeat(64),
                size_bytes: 17,
                ..original.clone()
            },
        ];
        let verified = BTreeSet::from([original.sha256.clone()]);
        let plan = plan_payloads(
            &files,
            &verified,
            &BTreeMap::from([(original.payload_path(), 100)]),
        )?;
        assert_eq!(plan.reuse.len(), 1);
        assert_eq!(plan.upload, [&files[2]]);
        assert_eq!(plan.upload_bytes, 17);

        let missing = plan_payloads(&files, &verified, &BTreeMap::new())?;
        assert_eq!(missing.upload.len(), 2);
        assert_eq!(missing.upload_bytes, 117);
        Ok(())
    }
}
